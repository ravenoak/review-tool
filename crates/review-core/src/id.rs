//! Hunk identity: the fingerprint and the id (ADR 0013).
//!
//! Neither value holds a line number, so a hunk keeps its identity when lines
//! above it are added or removed. Both err toward "stale": a change to the hunk
//! or to the lines around it gives a new value, and a reviewed mark is never
//! carried to content it was not given for.

use std::collections::HashMap;

use sha2::{Digest, Sha256};

use crate::linediff::{LineHunk, lines};

/// Lines of unchanged context read on each side of a hunk.
const CONTEXT_LINES: usize = 3;

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Fingerprint of one hunk: lowercase hex SHA-256 over these fields, in this
/// order, with one NUL byte between each two of them:
///
/// 1. the old path (empty if `None`)
/// 2. the new path (empty if `None`)
/// 3. the removed bytes: the lines `old[h.old_start .. h.old_start + h.old_len]`
/// 4. the added bytes: the lines `new[h.new_start .. h.new_start + h.new_len]`
/// 5. up to 3 lines of `old` right before the removed lines
/// 6. up to 3 lines of `old` right after the removed lines
/// 7. `file_identity`
///
/// Lines are raw bytes with their terminators, as [`crate::split_lines`] gives
/// them. Nothing is normalized and no line number is hashed.
/// Near the start or end of the file there are fewer than 3 context lines.
///
/// A line hunk passes `&[]` as `file_identity`. A hunk with no lines (a pure
/// rename, a mode change, a file that is not analyzed) is `0, 0, 0, 0`, and its
/// caller passes `"{old_mode:o}:{new_mode:o}:{old_oid}:{new_oid}"` with empty
/// strings for an absent value. Without that, a binary file changed to other
/// content would keep the same paths, the same empty hunk and so the same
/// fingerprint, and a reviewed mark would carry over to content nobody looked
/// at. With it, any change to the content, the mode or the object changes the
/// fingerprint.
///
/// A hunk that lies outside `old` or `new` hashes whatever lines exist and
/// never panics.
pub fn hunk_fingerprint(
    old: &[u8],
    new: &[u8],
    h: &LineHunk,
    old_path: Option<&[u8]>,
    new_path: Option<&[u8]>,
    file_identity: &[u8],
) -> String {
    let mut sha = Sha256::new();
    let removed_end = h.old_start.saturating_add(h.old_len);
    let context_start = h.old_start.saturating_sub(CONTEXT_LINES);

    sha.update(old_path.unwrap_or_default());
    sha.update([0]);
    sha.update(new_path.unwrap_or_default());
    sha.update([0]);
    for line in lines(old).skip(h.old_start).take(h.old_len) {
        sha.update(line);
    }
    sha.update([0]);
    for line in lines(new).skip(h.new_start).take(h.new_len) {
        sha.update(line);
    }
    sha.update([0]);
    for line in lines(old)
        .skip(context_start)
        .take(h.old_start - context_start)
    {
        sha.update(line);
    }
    sha.update([0]);
    for line in lines(old).skip(removed_end).take(CONTEXT_LINES) {
        sha.update(line);
    }
    sha.update([0]);
    sha.update(file_identity);
    hex(&sha.finalize())
}

/// Id of one hunk: lowercase hex SHA-256 over the fingerprint text, a NUL byte,
/// the ordinal in decimal, a NUL byte, and the group size in decimal. The
/// fingerprint is hex and the numbers are digits, so no field can contain a
/// NUL and the three fields cannot be confused.
///
/// `ordinal` counts the earlier hunks in the same file with the same
/// fingerprint, and `group_size` is how many hunks in that file have it, this
/// one included. Equal hunks in one file are told apart by position alone. The
/// group size makes every id in the group change when a new identical hunk
/// appears, so a mark made for the old group goes stale. Without it, the ids
/// of the first hunks would stay and a mark could land on a different
/// location. A stale mark is the safe outcome (R20).
pub fn hunk_id(fingerprint: &str, ordinal: usize, group_size: usize) -> String {
    let mut sha = Sha256::new();
    sha.update(fingerprint.as_bytes());
    sha.update([0]);
    sha.update(ordinal.to_string().as_bytes());
    sha.update([0]);
    sha.update(group_size.to_string().as_bytes());
    hex(&sha.finalize())
}

/// Ids for the hunks of one file, given their fingerprints in file order. Each
/// id uses the hunk's ordinal among earlier equal fingerprints and the number
/// of hunks in the file with that fingerprint.
pub fn assign_ids(fingerprints: &[String]) -> Vec<String> {
    let mut sizes: HashMap<&str, usize> = HashMap::new();
    for fp in fingerprints {
        *sizes.entry(fp.as_str()).or_insert(0) += 1;
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    fingerprints
        .iter()
        .map(|fp| {
            let ordinal = seen.entry(fp.as_str()).or_insert(0);
            let id = hunk_id(fp, *ordinal, sizes[fp.as_str()]);
            *ordinal += 1;
            id
        })
        .collect()
}
