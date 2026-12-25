//! Line diff over raw bytes (I1: what is shown adds up to the raw diff).

use gix::diff::blob::{Algorithm, Diff, InternedInput};

/// One changed region, in 0-based line offsets and line counts. A hunk with no
/// line changes is `0, 0, 0, 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineHunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
}

/// The line diff asserts that each side has fewer than `i32::MAX` lines. A line
/// is at least one byte, so a side shorter than this many bytes always passes.
const MAX_DIFF_BYTES: usize = i32::MAX as usize;

/// The lines of `data`, each with its terminator. A line ends after `\n`; a
/// last line without one is a line of its own; `\r` is part of its line. This
/// is the one tokenizer for the diff, `apply_hunks` and the fingerprint, and it
/// matches how the diff engine splits `&[u8]`.
pub(crate) fn lines(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = data;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .iter()
            .position(|&b| b == b'\n')
            .map_or(rest.len(), |p| p + 1);
        let (line, tail) = rest.split_at(end);
        rest = tail;
        Some(line)
    })
}

/// The number of lines in `data`, counted by newline bytes, with a last line
/// that has none counted as one. The same split as `split_lines`, without the
/// allocation, and the unit of `Options::max_total_diff_lines` (R36).
pub fn line_count(data: &[u8]) -> u64 {
    let ended = data.iter().filter(|&&b| b == b'\n').count() as u64;
    // A last line with no terminator is a line, and an empty text has none.
    ended + u64::from(data.last().is_some_and(|&b| b != b'\n'))
}

/// Splits bytes into lines that keep their terminator.
pub fn split_lines(data: &[u8]) -> Vec<&[u8]> {
    lines(data).collect()
}

/// Line hunks that turn `old` into `new`: Histogram, then the slider heuristics
/// git uses. The hunks are sorted, do not overlap, lie inside both texts and
/// carry no context lines. Identical inputs give none.
///
/// Input of `i32::MAX` bytes or more is not diffed (the engine would panic).
/// It gets one hunk that covers both files whole, so nothing is dropped.
pub fn diff_lines(old: &[u8], new: &[u8]) -> Vec<LineHunk> {
    diff_lines_limited(old, new, MAX_DIFF_BYTES)
}

fn diff_lines_limited(old: &[u8], new: &[u8], limit: usize) -> Vec<LineHunk> {
    if old.len() >= limit || new.len() >= limit {
        let (old_len, new_len) = (lines(old).count(), lines(new).count());
        if old_len + new_len == 0 {
            return Vec::new();
        }
        return vec![LineHunk {
            old_start: 0,
            old_len,
            new_start: 0,
            new_len,
        }];
    }
    let input = InternedInput::new(old, new);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    diff.hunks()
        .map(|h| LineHunk {
            old_start: h.before.start as usize,
            old_len: (h.before.end - h.before.start) as usize,
            new_start: h.after.start as usize,
            new_len: (h.after.end - h.after.start) as usize,
        })
        .collect()
}

/// Rebuilds `new` from `old` and the hunks: lines of `old` between hunks, and
/// for each hunk the lines of `new` it names. With hunks from `diff_lines` for
/// the same two texts the result is `new`, byte for byte.
///
/// Hunks that are unsorted, overlapping or out of range cannot panic this. The
/// ranges are clamped, and the bytes are then unspecified (and in practice not
/// `new`, which is what a conservation check looks for).
pub fn apply_hunks(old: &[u8], new: &[u8], hunks: &[LineHunk]) -> Vec<u8> {
    let (old_lines, new_lines) = (split_lines(old), split_lines(new));
    let mut out = Vec::with_capacity(new.len());
    let mut cur = 0;
    for h in hunks {
        let start = h.old_start.max(cur).min(old_lines.len());
        out.extend(old_lines[cur..start].concat());
        let from = h.new_start.min(new_lines.len());
        let to = from.saturating_add(h.new_len).min(new_lines.len());
        out.extend(new_lines[from..to].concat());
        cur = h
            .old_start
            .saturating_add(h.old_len)
            .max(start)
            .min(old_lines.len());
    }
    out.extend(old_lines[cur..].concat());
    out
}

/// What is wrong with a hunk list, and where. See [`validate_hunks`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HunkError {
    /// The position of the first bad hunk. `hunks.len()` for a problem with
    /// the lines after the last hunk.
    pub index: usize,
    pub problem: HunkProblem,
}

/// The ways a hunk list can be wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkProblem {
    /// A line hunk with no old lines and no new lines, but not all zeros.
    Empty,
    /// A range that ends past the lines of its side, or overflows.
    Range,
    /// A hunk that starts before the previous one ends, on either side.
    Overlap,
    /// The unchanged lines between two hunks differ in count on the two sides.
    Shift,
    /// The unchanged lines after the last hunk differ in count on the two sides.
    Tail,
}

impl HunkProblem {
    /// A stable short code, for error messages.
    pub fn code(self) -> &'static str {
        match self {
            HunkProblem::Empty => "hunk_empty",
            HunkProblem::Range => "hunk_range",
            HunkProblem::Overlap => "hunk_overlap",
            HunkProblem::Shift => "hunk_shift",
            HunkProblem::Tail => "hunk_tail",
        }
    }
}

/// Checks hunks that came from outside (a model that may be tampered) against
/// the line counts of the two texts, with checked arithmetic. Never allocates
/// and never panics, whatever the values.
///
/// The hunks are well formed when each one
/// * has lines (`old_len` or `new_len` above 0; the zero-line hunk of the model
///   is not a line hunk),
/// * lies inside its text (`start + len <= lines`, no overflow),
/// * starts at or after the end of the previous hunk, on both sides, so the
///   list is sorted and no hunk repeats or overlaps, and
/// * is followed by the same number of unchanged lines on both sides, up to
///   the next hunk and after the last one. That is the same as
///   `new_start == old_start + (the sum of earlier new_len - old_len)`, so
///   hunks cannot be reordered or moved on one side only.
///
/// Every list that [`diff_lines`] returns for two texts passes with their line
/// counts (`split_lines(..).len()`). The check is symmetric: the hunks with
/// the two sides swapped pass against the swapped counts.
///
/// [`apply_hunks`] must never be the validator: it clamps what is out of range,
/// and a repeated hunk makes it emit that many copies of the new lines.
pub fn validate_hunks(
    old_lines: usize,
    new_lines: usize,
    hunks: &[LineHunk],
) -> Result<(), HunkError> {
    // Where the previous hunk ended, on each side.
    let (mut old_pos, mut new_pos) = (0usize, 0usize);
    for (index, h) in hunks.iter().enumerate() {
        let bad = |problem| HunkError { index, problem };
        if h.old_len == 0 && h.new_len == 0 {
            return Err(bad(HunkProblem::Empty));
        }
        let end = |start: usize, len: usize, lines: usize| {
            start.checked_add(len).filter(|end| *end <= lines)
        };
        let (Some(old_end), Some(new_end)) = (
            end(h.old_start, h.old_len, old_lines),
            end(h.new_start, h.new_len, new_lines),
        ) else {
            return Err(bad(HunkProblem::Range));
        };
        if h.old_start < old_pos || h.new_start < new_pos {
            return Err(bad(HunkProblem::Overlap));
        }
        // Neither subtraction can underflow: the test above passed.
        if h.old_start - old_pos != h.new_start - new_pos {
            return Err(bad(HunkProblem::Shift));
        }
        (old_pos, new_pos) = (old_end, new_end);
    }
    // `old_pos <= old_lines` and `new_pos <= new_lines` hold by the range test.
    if old_lines - old_pos != new_lines - new_pos {
        return Err(HunkError {
            index: hunks.len(),
            problem: HunkProblem::Tail,
        });
    }
    Ok(())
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
