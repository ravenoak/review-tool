//! A root tree written entry by entry, in the order given, for the tests of a
//! name that repeats in a directory (review G1). Builders only: the tests that
//! use them live in `review-core`. Every name here is invented.

use std::collections::BTreeMap;

use super::hostile::{commit_tree, literal_tree};
use super::{GITLINK_OID, hash_blob};
use crate::{RepoBuilder, Scenario};

/// What one entry of a tree built by `ordered_root` holds.
#[derive(Debug, Clone, Copy)]
pub enum Ent<'a> {
    /// A regular file with these bytes (mode 100644).
    File(&'a [u8]),
    /// A symlink to this target (mode 120000).
    Symlink(&'a str),
    /// A submodule (mode 160000) whose commit no object store holds.
    Submodule,
    /// A directory (mode 40000) with these entries, in this order.
    Dir(&'a [(&'a str, Ent<'a>)]),
    /// The file that changes: a regular file with the `old` bytes in `base` and
    /// the `new` bytes in `head`.
    Edited,
}

fn blob_of(repo: &mut RepoBuilder, blobs: &mut BTreeMap<Vec<u8>, String>, bytes: &[u8]) -> String {
    if let Some(oid) = blobs.get(bytes) {
        return oid.clone();
    }
    let oid = hash_blob(repo, bytes);
    blobs.insert(bytes.to_vec(), oid.clone());
    oid
}

fn write_dir(
    repo: &mut RepoBuilder,
    blobs: &mut BTreeMap<Vec<u8>, String>,
    entries: &[(&str, Ent)],
    edited: &str,
) -> String {
    let rows: Vec<(&str, &str, String)> = entries
        .iter()
        .map(|(name, ent)| match ent {
            Ent::File(bytes) => ("100644", *name, blob_of(repo, blobs, bytes)),
            Ent::Symlink(target) => ("120000", *name, blob_of(repo, blobs, target.as_bytes())),
            Ent::Submodule => ("160000", *name, GITLINK_OID.to_owned()),
            Ent::Dir(inner) => ("40000", *name, write_dir(repo, blobs, inner, edited)),
            Ent::Edited => ("100644", *name, edited.to_owned()),
        })
        .collect();
    let rows: Vec<(&str, &str, &str)> = rows.iter().map(|(m, n, i)| (*m, *n, i.as_str())).collect();
    literal_tree(repo, &rows)
}

/// Two commits whose root holds `root`, in the order given (not git's order, and
/// a name may repeat: `hash-object --literally` keeps what git would refuse).
/// `Ent::Edited` is the one file that changes, from `old` to `new`.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn ordered_root(root: &[(&str, Ent)], old: &[u8], new: &[u8]) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let before = write_dir(&mut repo, &mut blobs, root, &old);
    let after = write_dir(&mut repo, &mut blobs, root, &new);
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}
