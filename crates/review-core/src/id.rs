//! Hunk identity: the fingerprint and the id (ADR 0013).
//!
//! Neither value holds a line number, so a hunk keeps its identity when lines
//! above it are added or removed. Both err toward "stale": a change to the hunk
//! or to the lines around it gives a new value, and a reviewed mark is never
//! carried to content it was not given for.

use std::collections::HashMap;

use sha2::{Digest, Sha256};

use crate::linediff::{LineHunk, line_block};

/// Lines of unchanged context read on each side of a hunk.
const CONTEXT_LINES: usize = 3;

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hashes a count or a length as 8 bytes, little endian.
fn put_u64(sha: &mut Sha256, n: usize) {
    sha.update((n as u64).to_le_bytes());
}

/// A path: one byte, 0 for absent and 1 for present, then for a present path
/// its length and its bytes. An absent path differs from an empty one.
fn put_path(sha: &mut Sha256, path: Option<&[u8]>) {
    match path {
        None => sha.update([0]),
        Some(p) => {
            sha.update([1]);
            put_u64(sha, p.len());
            sha.update(p);
        }
    }
}

/// A block of lines: the number of lines, the number of bytes, the bytes.
fn put_block(sha: &mut Sha256, (bytes, count): (&[u8], usize)) {
    put_u64(sha, count);
    put_u64(sha, bytes.len());
    sha.update(bytes);
}

/// Fingerprint of one hunk: lowercase hex SHA-256 over the fields below, in
/// this order. Every variable-length field carries its length, so no two
/// different inputs give the same bytes to hash, whatever bytes the content
/// holds (a NUL included). `u64` is 8 bytes, little endian.
///
/// 1. old path: `0x00` if `None`, else `0x01`, `u64` length, the bytes
/// 2. new path: the same
/// 3. removed block: `u64` line count, `u64` byte length, the bytes of the
///    lines `old[h.old_start .. h.old_start + h.old_len]`
/// 4. added block: the same for `new[h.new_start .. h.new_start + h.new_len]`
/// 5. context before: the same block for up to 3 lines of `old` right before
///    the removed lines (fewer near the start of the file)
/// 6. context after: the same block for up to 3 lines of `old` right after the
///    removed lines (fewer near the end)
/// 7. `file_identity`: `u64` length, the bytes
///
/// Lines are raw bytes with their terminators, as [`crate::split_lines`] gives
/// them. Nothing is normalized and no line number is hashed.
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

    put_path(&mut sha, old_path);
    put_path(&mut sha, new_path);
    put_block(&mut sha, line_block(old, h.old_start, h.old_len));
    put_block(&mut sha, line_block(new, h.new_start, h.new_len));
    put_block(
        &mut sha,
        line_block(old, context_start, h.old_start - context_start),
    );
    put_block(&mut sha, line_block(old, removed_end, CONTEXT_LINES));
    put_u64(&mut sha, file_identity.len());
    sha.update(file_identity);
    hex(&sha.finalize())
}

/// Id of one hunk: lowercase hex SHA-256 over these fields, in this order.
/// `u64` is 8 bytes, little endian.
///
/// 1. the fingerprint text: `u64` length, the bytes
/// 2. `ordinal` as a `u64`
/// 3. `group_size` as a `u64`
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
    put_u64(&mut sha, fingerprint.len());
    sha.update(fingerprint.as_bytes());
    put_u64(&mut sha, ordinal);
    put_u64(&mut sha, group_size);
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

/// File identity for a line hunk. Stub.
pub fn line_file_identity(_old_mode: Option<u32>, _new_mode: Option<u32>) -> Vec<u8> {
    Vec::new()
}

/// File identity for a hunk with no lines. Stub.
pub fn empty_hunk_file_identity(
    _old_mode: Option<u32>,
    _new_mode: Option<u32>,
    _old_oid: Option<&str>,
    _new_oid: Option<&str>,
) -> Vec<u8> {
    Vec::new()
}

/// Fingerprints of all the hunks of one file. Stub.
pub fn file_fingerprints(
    _old: &[u8],
    _new: &[u8],
    _hunks: &[LineHunk],
    _old_path: Option<&[u8]>,
    _new_path: Option<&[u8]>,
    _file_identity: &[u8],
) -> Vec<String> {
    Vec::new()
}
