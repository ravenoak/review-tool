//! Hunk identity: the fingerprint and the id (ADR 0013).
//!
//! Neither value holds a line number, so a hunk keeps its identity when lines
//! above it are added or removed. Both err toward "stale": a change to the hunk
//! or to the up to 3 old-blob lines on each side of it gives a new value, and a
//! reviewed mark is never carried to content it was not given for. The context
//! is read from the old blob only, so an edit in `new` at least one unchanged
//! line away from a hunk leaves that hunk's fingerprint alone, and the edit
//! shows as its own new hunk.

use std::collections::HashMap;

use sha2::{Digest, Sha256};

use crate::linediff::{LineHunk, split_lines};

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
fn put_block(sha: &mut Sha256, block: &[&[u8]]) {
    put_u64(sha, block.len());
    put_u64(sha, block.iter().map(|l| l.len()).sum());
    for line in block {
        sha.update(line);
    }
}

/// `count` lines from `start`, fewer if the text ends first, and none if it
/// starts past the end.
fn range<'a, 'b>(lines: &'b [&'a [u8]], start: usize, count: usize) -> &'b [&'a [u8]] {
    let start = start.min(lines.len());
    &lines[start..start.saturating_add(count).min(lines.len())]
}

/// The one implementation, over text that is already split into lines.
fn fingerprint(
    old: &[&[u8]],
    new: &[&[u8]],
    h: &LineHunk,
    old_path: Option<&[u8]>,
    new_path: Option<&[u8]>,
    file_identity: &[u8],
) -> String {
    let mut sha = Sha256::new();
    let context_start = h.old_start.saturating_sub(CONTEXT_LINES);

    put_path(&mut sha, old_path);
    put_path(&mut sha, new_path);
    put_block(&mut sha, range(old, h.old_start, h.old_len));
    put_block(&mut sha, range(new, h.new_start, h.new_len));
    put_block(
        &mut sha,
        range(old, context_start, h.old_start - context_start),
    );
    put_block(
        &mut sha,
        range(old, h.old_start.saturating_add(h.old_len), CONTEXT_LINES),
    );
    put_u64(&mut sha, file_identity.len());
    sha.update(file_identity);
    hex(&sha.finalize())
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
/// `file_identity` is part of every fingerprint, so a reviewed mark never
/// carries over to a file whose identity changed. Build it with
/// [`line_file_identity`] for a line hunk (the modes) and with
/// [`empty_hunk_file_identity`] for a hunk with no lines (the modes and the
/// oids, length-framed). A hunk with no lines (a pure rename, a mode change, a file that is
/// not analyzed) is `0, 0, 0, 0`. Without the oids, a binary file changed to
/// other content would keep the same paths, modes and empty hunk, and so the
/// same fingerprint. Oids stay out of line hunks: an oid changes when any hunk
/// of the file changes, which would end hunk-level carry-over.
///
/// A hunk that lies outside `old` or `new` hashes whatever lines exist and
/// never panics. This splits both texts on every call. For all the hunks of one
/// file use [`file_fingerprints`], which splits once.
pub fn hunk_fingerprint(
    old: &[u8],
    new: &[u8],
    h: &LineHunk,
    old_path: Option<&[u8]>,
    new_path: Option<&[u8]>,
    file_identity: &[u8],
) -> String {
    fingerprint(
        &split_lines(old),
        &split_lines(new),
        h,
        old_path,
        new_path,
        file_identity,
    )
}

/// The fingerprint of every hunk of one file, in the order of `hunks`. Each
/// equals [`hunk_fingerprint`] for that hunk. The texts are split once, so the
/// work per hunk does not depend on the size of the file.
pub fn file_fingerprints(
    old: &[u8],
    new: &[u8],
    hunks: &[LineHunk],
    old_path: Option<&[u8]>,
    new_path: Option<&[u8]>,
    file_identity: &[u8],
) -> Vec<String> {
    let (old, new) = (split_lines(old), split_lines(new));
    hunks
        .iter()
        .map(|h| fingerprint(&old, &new, h, old_path, new_path, file_identity))
        .collect()
}

/// Modes as octal, empty for an absent mode.
fn modes(old_mode: Option<u32>, new_mode: Option<u32>) -> String {
    let octal = |m: Option<u32>| m.map(|m| format!("{m:o}")).unwrap_or_default();
    format!("{}:{}", octal(old_mode), octal(new_mode))
}

/// `file_identity` for a line hunk: `"{old_mode:o}:{new_mode:o}"`, with an empty
/// string for an absent mode, for example `100644:100755`. The modes are in
/// every hunk, so a chmod makes all the hunks of the file stale. There is
/// deliberately no oid: it changes when any other hunk of the file changes.
pub fn line_file_identity(old_mode: Option<u32>, new_mode: Option<u32>) -> Vec<u8> {
    modes(old_mode, new_mode).into_bytes()
}

/// `file_identity` for a hunk with no lines. With no line content to tell
/// versions apart, the oids do it. Length-framed like the fingerprint (R21), in
/// this order, `u64` being 8 bytes little endian:
///
/// 1. the modes text `"{old_mode:o}:{new_mode:o}"` (empty for an absent mode),
///    as a `u64` length and the bytes
/// 2. the old oid: `0x00` if `None`, else `0x01`, `u64` length, the bytes
/// 3. the new oid: the same
///
/// A missing oid differs from an empty one, and no text inside an oid can move
/// a boundary. The callers pass lowercase hex oids.
pub fn empty_hunk_file_identity(
    old_mode: Option<u32>,
    new_mode: Option<u32>,
    old_oid: Option<&str>,
    new_oid: Option<&str>,
) -> Vec<u8> {
    let modes = modes(old_mode, new_mode);
    let mut out = Vec::new();
    out.extend_from_slice(&(modes.len() as u64).to_le_bytes());
    out.extend_from_slice(modes.as_bytes());
    for oid in [old_oid, new_oid] {
        match oid {
            None => out.push(0),
            Some(oid) => {
                out.push(1);
                out.extend_from_slice(&(oid.len() as u64).to_le_bytes());
                out.extend_from_slice(oid.as_bytes());
            }
        }
    }
    out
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
