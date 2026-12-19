//! Line diff over raw bytes (I1: what is shown adds up to the raw diff).

/// One changed region, in 0-based line offsets and line counts. A hunk with no
/// line changes is `0, 0, 0, 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineHunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
}

/// Splits bytes into lines that keep their terminator.
pub fn split_lines(_data: &[u8]) -> Vec<&[u8]> {
    Vec::new()
}

/// Line hunks that turn `old` into `new`.
pub fn diff_lines(old: &[u8], new: &[u8]) -> Vec<LineHunk> {
    diff_lines_limited(old, new, i32::MAX as usize)
}

/// Rebuilds `new` from `old` and the hunks.
pub fn apply_hunks(old: &[u8], _new: &[u8], _hunks: &[LineHunk]) -> Vec<u8> {
    old.to_vec()
}

fn diff_lines_limited(_old: &[u8], _new: &[u8], _limit: usize) -> Vec<LineHunk> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_keeps_terminators() {
        assert_eq!(split_lines(b""), Vec::<&[u8]>::new());
        assert_eq!(split_lines(b"a\n"), vec![&b"a\n"[..]]);
        assert_eq!(split_lines(b"a\nb"), vec![&b"a\n"[..], &b"b"[..]]);
        assert_eq!(
            split_lines(b"a\r\n\nb\n"),
            vec![&b"a\r\n"[..], &b"\n"[..], &b"b\n"[..]]
        );
        assert_eq!(split_lines(b"\n\n"), vec![&b"\n"[..], &b"\n"[..]]);
    }

    #[test]
    fn size_guard_returns_one_whole_file_hunk() {
        let old = b"a\nb\nc\n";
        let new = b"a\nB\nc\nd";
        // The limit is on byte length: either side at or over it trips the guard.
        let guarded = diff_lines_limited(old, new, new.len());
        assert_eq!(
            guarded,
            vec![LineHunk {
                old_start: 0,
                old_len: 3,
                new_start: 0,
                new_len: 4
            }]
        );
        assert_eq!(apply_hunks(old, new, &guarded), new);
        let guarded = diff_lines_limited(old, new, old.len());
        assert_eq!(guarded.len(), 1);
        // One byte under the limit on both sides: the normal diff runs.
        let normal = diff_lines_limited(old, new, new.len() + 1);
        assert_eq!(
            normal,
            vec![
                LineHunk {
                    old_start: 1,
                    old_len: 1,
                    new_start: 1,
                    new_len: 1
                },
                LineHunk {
                    old_start: 3,
                    old_len: 0,
                    new_start: 3,
                    new_len: 1
                }
            ]
        );
    }

    #[test]
    fn size_guard_covers_a_side_that_is_empty() {
        let guarded = diff_lines_limited(b"", b"abc\n", 4);
        assert_eq!(
            guarded,
            vec![LineHunk {
                old_start: 0,
                old_len: 0,
                new_start: 0,
                new_len: 1
            }]
        );
    }
}
