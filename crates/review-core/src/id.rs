//! Hunk identity: the fingerprint and the id (ADR 0013).

use crate::linediff::LineHunk;

/// Fingerprint of one hunk. See the module docs for the layout.
pub fn hunk_fingerprint(
    _old: &[u8],
    _new: &[u8],
    _h: &LineHunk,
    _old_path: Option<&[u8]>,
    _new_path: Option<&[u8]>,
    _file_identity: &[u8],
) -> String {
    String::new()
}

/// Id of one hunk.
pub fn hunk_id(_fingerprint: &str, _ordinal: usize) -> String {
    String::new()
}

/// Ids for one file's hunks, in order.
pub fn assign_ids(_fingerprints: &[String]) -> Vec<String> {
    Vec::new()
}
