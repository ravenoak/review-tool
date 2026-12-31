//! Named fixture scenarios for the repository-open and file-change tests.
//!
//! Scenarios that `Repo::open` accepts are listed in `openable_scenarios`.
//! The ones it must refuse (`with_alternates`, `shallow`) are exported by name
//! only. `sha256` and `reftable` are exported by name, and listed only if the
//! engine reads them correctly.
//!
//! The scenarios sit in modules by theme. This file holds what more than one
//! of them uses, and re-exports every public item, so the crate's public paths
//! do not depend on the split.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use crate::RepoBuilder;

mod changes;
mod clause_matches;
mod clauses;
mod cohorts;
mod config;
mod flags;
mod governs;
mod hostile;
mod mixed;
mod moves;
mod open;
mod parse;
mod poisoned;
mod rules;
mod symbols;
mod test_links;
mod unchanged;
mod uses;
mod wording;

pub use changes::*;
pub use clause_matches::*;
pub use clauses::*;
pub use cohorts::*;
pub use config::*;
pub use flags::*;
pub use governs::*;
pub use hostile::*;
pub use mixed::*;
pub use moves::*;
pub use open::*;
pub use parse::*;
pub use poisoned::*;
pub use rules::*;
pub use symbols::*;
pub use test_links::*;
pub use unchanged::*;
pub use uses::*;
pub use wording::*;

/// Path and bytes at `head` in `sha256`, `reftable`, `annotated_tag` and the
/// other two-commit scenarios.
pub const BASIC_PATH: &str = "a.txt";
pub const BASIC_HEAD_BYTES: &[u8] = b"one\nmore\n";

/// Two commits: `a.txt` changes and `dir/b.txt` appears.
fn two_commits(repo: &mut RepoBuilder) -> (String, String) {
    repo.write(BASIC_PATH, b"one\n");
    let base = repo.commit("first");
    repo.write(BASIC_PATH, BASIC_HEAD_BYTES);
    repo.write("dir/b.txt", b"two\n");
    let head = repo.commit("second");
    (base, head)
}

// ---- file-level change scenarios (Task 4) ----
//
// Each has a seed commit (`base`) and one change commit (`head`). Contents are
// invented. The test file `crates/review-core/tests/changes.rs` names the paths.

/// The id of a submodule commit that no object store holds.
pub const GITLINK_OID: &str = "1111111111111111111111111111111111111111";

/// The id of the empty blob.
pub const EMPTY_BLOB_OID: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

/// `n` lines that start with `tag`, so files with different tags share no
/// line. Line `edit` (1-based), if given, is changed.
fn numbered(tag: &str, n: usize, edit: Option<usize>) -> Vec<u8> {
    (1..=n)
        .map(|i| {
            if edit == Some(i) {
                format!("{tag} line {i} EDITED\n")
            } else {
                format!("{tag} line {i}\n")
            }
        })
        .collect::<String>()
        .into_bytes()
}

/// Stages one index entry with git's plumbing: no work tree file is needed,
/// and the name may be any bytes except NUL.
fn stage_entry(repo: &mut RepoBuilder, mode: &str, oid: &str, path: &[u8]) {
    let mut spec = format!("{mode},{oid},").into_bytes();
    spec.extend_from_slice(path);
    repo.git(&[
        OsStr::new("update-index"),
        OsStr::new("--add"),
        OsStr::new("--cacheinfo"),
        OsStr::from_bytes(&spec),
    ]);
}

/// Commits what is in the index, with no `add --all` (which would unstage an
/// entry that has no work tree file). Advances the commit clock like `commit`.
fn commit_index(repo: &mut RepoBuilder, msg: &str) -> String {
    repo.git(&["commit", "--quiet", "--allow-empty", "-m", msg]);
    let oid = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.commits += 1;
    oid
}

/// Writes a blob of `bytes` into the object store and returns its id.
fn hash_blob(repo: &mut RepoBuilder, bytes: &[u8]) -> String {
    repo.write("scratch.tmp", bytes);
    let oid = repo
        .git(&["hash-object", "-w", "scratch.tmp"])
        .trim()
        .to_owned();
    repo.remove("scratch.tmp");
    oid
}

/// The bytes of a hex string, or `None` if it is not hex of even length. It
/// never slices the text, so no input can panic it.
fn unhex(hex: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| char::from(b).to_digit(16);
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    hex.as_bytes()
        .chunks(2)
        .map(|pair| u8::try_from(digit(pair[0])? * 16 + digit(pair[1])?).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::unhex;

    #[test]
    fn unhex_reads_hex_and_refuses_the_rest() {
        assert_eq!(unhex("0aFf"), Some(vec![0x0a, 0xff]));
        assert_eq!(unhex(""), Some(vec![]));
        // Not hex, odd length, a sign, and a multi-byte character that a
        // byte-wise slice would split.
        assert_eq!(unhex("zz"), None);
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("+1"), None);
        assert_eq!(unhex("é1"), None);
    }
}
