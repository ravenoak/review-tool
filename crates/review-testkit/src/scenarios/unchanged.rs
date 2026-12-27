//! Scenarios for the unchanged-file scan of `uses` (M1.5b Task 33, R79).
//! Builders only: the tests that use them live in `review-core`. Every name
//! here is invented.
//!
//! Each scenario has one directory, `src/`, whose file `lib.rs` changes between
//! `base` and `head`. The other entries of the directory are the same in both
//! commits.

use std::collections::BTreeMap;

use super::hash_blob;
use super::hostile::{commit_tree, literal_tree};
use crate::{RepoBuilder, Scenario};

/// The directory that every scenario of this file fills.
pub const SIBLINGS_DIR: &str = "src";
/// The file in it that changes between `base` and `head`.
pub const SIBLINGS_CHANGED: &str = "src/lib.rs";

/// The id of `bytes` as a blob, written once for each distinct content.
fn blob_of(repo: &mut RepoBuilder, blobs: &mut BTreeMap<Vec<u8>, String>, bytes: &[u8]) -> String {
    if let Some(oid) = blobs.get(bytes) {
        return oid.clone();
    }
    let oid = hash_blob(repo, bytes);
    blobs.insert(bytes.to_vec(), oid.clone());
    oid
}

/// Two commits whose root holds only `src/`, made of `entries` (name, mode, id)
/// with `lib.rs` at the id `old` in `base` and `new` in `head`. `lib.rs` is not
/// among `entries`. The tree is in git's order, or with `as_given` the entries
/// come in the order they are given and `lib.rs` is last.
fn commit_siblings(
    repo: &mut RepoBuilder,
    entries: &[(String, &str, String)],
    old: &str,
    new: &str,
    as_given: bool,
) -> (String, String) {
    let mut tree = |lib: &str| {
        let mut all: Vec<(&str, &str, &str)> = entries
            .iter()
            .map(|(n, m, i)| (n.as_str(), *m, i.as_str()))
            .collect();
        all.push(("lib.rs", "100644", lib));
        if !as_given {
            all.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        }
        let lines: Vec<(&str, &str, &str)> = all.iter().map(|(n, m, i)| (*m, *n, *i)).collect();
        let dir = literal_tree(repo, &lines);
        literal_tree(repo, &[("40000", SIBLINGS_DIR, &dir)])
    };
    let (before, after) = (tree(old), tree(new));
    let base = commit_tree(repo, &before, None, "base");
    let head = commit_tree(repo, &after, Some(&base), "head");
    (base, head)
}

/// `src/` holds `lib.rs`, which changes from `old` to `new`, and `n` files
/// `f000000.rs`, `f000001.rs` and so on that all hold `sibling`: one blob at `n`
/// paths. One tree object in each commit, written with `hash-object
/// --literally`, so a directory of 100,000 entries costs no work tree.
///
/// Not git-safe, like the other hand-written trees (R17b): exported by name
/// only. It runs no program, and git is not called after the last write.
pub fn wide_siblings(n: usize, old: &[u8], new: &[u8], sibling: &[u8]) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let one = blob_of(&mut repo, &mut blobs, sibling);
    let entries: Vec<(String, &str, String)> = (0..n)
        .map(|i| (format!("f{i:06}.rs"), "100644", one.clone()))
        .collect();
    let (base, head) = commit_siblings(&mut repo, &entries, &old, &new, false);
    Scenario { repo, base, head }
}

/// `src/` holds `lib.rs`, which changes from `old` to `new`, and the files of
/// `unchanged` (name, bytes). With `as_given` the entries of the tree are in the
/// order of `unchanged` (and `lib.rs` last), not in git's order: a tree that no
/// git client writes, whose entries mean the same.
///
/// Not git-safe (R17b), like `wide_siblings`.
pub fn siblings_in_order(
    unchanged: &[(&str, &[u8])],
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
    let entries: Vec<(String, &str, String)> = unchanged
        .iter()
        .map(|(name, bytes)| {
            (
                (*name).to_owned(),
                "100644",
                blob_of(&mut repo, &mut blobs, bytes),
            )
        })
        .collect();
    let (base, head) = commit_siblings(&mut repo, &entries, &old, &new, as_given);
    Scenario { repo, base, head }
}

/// The id of a loose object whose file `lying_siblings` fills with bytes that
/// are not a zlib stream.
const CORRUPT_OID: &str = "abcccccccccccccccccccccccccccccccccccccc";

/// `src/` holds `lib.rs` (changes), `caller.rs` (a good file, `caller`), and
/// three entries that lie, all with a file mode: `lie_tree.rs` names a tree
/// object, `missing.rs` names an object that no store holds, and `corrupt.rs`
/// names an object whose file is not a zlib stream. A scan that reads them must
/// degrade and go on (R34).
///
/// Not git-safe (R17b), like `wide_siblings`.
pub fn lying_siblings(old: &[u8], new: &[u8], caller: &[u8]) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let caller = blob_of(&mut repo, &mut blobs, caller);
    let a_tree = literal_tree(&mut repo, &[]);
    repo.write(
        format!(".git/objects/{}/{}", &CORRUPT_OID[..2], &CORRUPT_OID[2..]),
        b"this is not a zlib stream",
    );
    let entries: Vec<(String, &str, String)> = vec![
        ("caller.rs".to_owned(), "100644", caller),
        ("lie_tree.rs".to_owned(), "100644", a_tree),
        ("missing.rs".to_owned(), "100644", "2".repeat(40)),
        ("corrupt.rs".to_owned(), "100644", CORRUPT_OID.to_owned()),
    ];
    let (base, head) = commit_siblings(&mut repo, &entries, &old, &new, false);
    Scenario { repo, base, head }
}

/// `src/` holds `lib.rs`, which changes from `old` to `new`, and one entry
/// `m.rs` for each of `copies`: the same name more than once, each with its own
/// bytes, in the order given. A tree that git would refuse as a duplicate entry.
///
/// Not git-safe (R17b), like `wide_siblings`.
pub fn duplicate_siblings(copies: &[&[u8]], old: &[u8], new: &[u8]) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let entries: Vec<(String, &str, String)> = copies
        .iter()
        .map(|bytes| {
            (
                "m.rs".to_owned(),
                "100644",
                blob_of(&mut repo, &mut blobs, bytes),
            )
        })
        .collect();
    let (base, head) = commit_siblings(&mut repo, &entries, &old, &new, true);
    Scenario { repo, base, head }
}

/// `dirs` directories `d000`, `d001` and so on, each holding `lib.rs` (which
/// changes from `old` to `new`) and `files` files `fNNNNN.rs` that all hold
/// `sibling`. The directories of one commit name ONE tree object, so a model
/// with 500 directories of 498 files each (249,000 entries) costs two trees.
///
/// Not git-safe (R17b), like `wide_siblings`.
pub fn shared_sibling_dirs(
    dirs: usize,
    files: usize,
    old: &[u8],
    new: &[u8],
    sibling: &[u8],
) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let one = blob_of(&mut repo, &mut blobs, sibling);
    let names: Vec<String> = (0..files).map(|i| format!("f{i:05}.rs")).collect();
    let dir_names: Vec<String> = (0..dirs).map(|i| format!("d{i:03}")).collect();
    let root = |repo: &mut RepoBuilder, lib: &str| {
        let mut entries: Vec<(&str, &str, &str)> = names
            .iter()
            .map(|n| ("100644", n.as_str(), one.as_str()))
            .collect();
        entries.push(("100644", "lib.rs", lib));
        entries.sort_by(|a, b| a.1.as_bytes().cmp(b.1.as_bytes()));
        let dir = literal_tree(repo, &entries);
        let rows: Vec<(&str, &str, &str)> = dir_names
            .iter()
            .map(|n| ("40000", n.as_str(), dir.as_str()))
            .collect();
        literal_tree(repo, &rows)
    };
    let (before, after) = (root(&mut repo, &old), root(&mut repo, &new));
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}
