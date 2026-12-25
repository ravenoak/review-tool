//! Caps and thresholds for one analysis.

/// Limits that keep an analysis bounded, with their defaults. They are
/// serialized, because the analyzer version hashes them (ADR 0012).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Options {
    /// Largest blob, in bytes, that gets a line diff.
    pub max_blob_bytes: u64,
    /// Most line hunks in one model.
    pub max_hunks: usize,
    /// Smallest similarity, 0.0 to 1.0, that makes a rename. Git's default is 0.5.
    pub rename_percentage: f32,
    /// Rename detection compares at most this many deleted files with this many
    /// added files. Past that it stops, and the model says so.
    pub rename_limit: usize,
    /// Most bytes the line diff may read in one model, old and new sides
    /// together, counted when a pair is diffed (a pair seen again in the same
    /// build is reused and not counted twice). Files after the one that would
    /// pass it degrade as `diff_budget_exceeded`, like the hunk cap. Must be
    /// above 0.
    pub max_total_diff_bytes: u64,
    /// Most lines the line diffs may read in one model, old and new sides
    /// together, counted by newline bytes (a last line without one counts) when
    /// a pair is diffed, before the diff runs (R36). It is the deterministic
    /// bound on diff time: the time of a diff follows the lines it reads and the
    /// shape of the text, and a clock would make the model depend on the
    /// machine. A pair seen again in the same build is reused and not counted
    /// twice. Files after the one that would pass it degrade as
    /// `diff_work_exceeded`, like the byte budget. Must be above 0.
    pub max_total_diff_lines: u64,
    /// Most changed entries the tree diff may list, counted while it is read:
    /// every added, deleted or modified file, and every directory that was
    /// added, removed or touched (it holds a changed entry), before renames are
    /// paired (so a rename counts as two). A file changed under three
    /// directories is four entries, and two files in two new directories are
    /// four. A change past it is refused with `Error::Usage` and no model is
    /// built (R35): the cost is per entry, so a degraded model would hold as
    /// many as a full one. Must be above 0.
    pub max_changed_files: usize,
    /// Most directories above any entry the tree diff may list (a file at
    /// `a/b/c.txt` has two), counted while the diff is walked. A change that
    /// lists an entry nested deeper is refused with `Error::Usage` and no model
    /// is built (R38): a path is copied at every level, so the time of a walk
    /// grows with the square of the depth. Must be above 0.
    pub max_tree_depth: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_blob_bytes: 1024 * 1024,
            max_hunks: 5_000,
            rename_percentage: 0.5,
            rename_limit: 1_000,
            max_total_diff_bytes: 64 * 1024 * 1024,
            max_total_diff_lines: 4_000_000,
            max_changed_files: 250_000,
            max_tree_depth: 1024,
        }
    }
}
