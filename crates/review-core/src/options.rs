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
    /// Most units of glob matching work in one model (R44). A tier glob
    /// evaluated against a path costs `(wildcards in the glob + 1) * (path
    /// length + 1)` units, and every glob of the rule set is evaluated for each
    /// path. The `paths` globs of the `[[governs]]` entries are charged the same
    /// way, once for the path that names the file (R72). Files are charged in
    /// the model's file order, the old and the new path both (once when equal). When a charge would pass the limit, that
    /// file and every later file get tier `t0`, every hunk gets the flag
    /// `config_error`, and `config.error` is `glob_work_exceeded`. A
    /// deterministic bound, so the model does not depend on the machine (I5).
    /// Must be above 0.
    pub max_glob_work: u64,
    /// Most parse work in one model, in bytes (R56). For each side tree-sitter
    /// parses, the charge is the larger of the side's length and the bytes the
    /// parser served for it (a lexer that re-scans asks for the input again, so
    /// the bytes served measure its work; a normal file serves 1.0 to 1.9 times
    /// its length). Before each side is parsed its length is checked, and the rest
    /// is added after it. A side that does not fit makes the file
    /// `parse_budget_exceeded` (even when its first side was clean), and once the
    /// total passes the limit every later file gets it too, with no parse, in
    /// file order, like the diff budgets (R30, R36); a side that tipped it keeps
    /// its verdict. The total ends past the limit by at most one side's cap. A
    /// side over 1 MiB is never parsed and not charged.
    /// A pair seen again in the same language is charged once. The sides of a
    /// changed governance Markdown file are charged their length, for each path,
    /// in file order (M3.1). It bounds the
    /// lexer work and, with the callback cap, the parse actions of the whole
    /// model, with counters only: no clock (I5). Must be above 0.
    pub max_total_parse_bytes: u64,
    /// Most identifier records the symbol index keeps in one model (R75): one
    /// 16-byte record for each identifier of each side that parsed clean, in
    /// file order. Past it the index of that side stops recording, and the next
    /// sides get none; definitions are still found, and the graph says so
    /// (`uses_records`). A count, so the model does not depend on the machine
    /// (I5). 0 keeps no records.
    pub max_index_records: usize,
    /// Most unchanged files the `uses` scan counts in one model (R79): each
    /// candidate path it visits, in path order, is one, whether or not it is
    /// read. Past it the scan stops and the graph says `uses_files`. 0 reads
    /// none. A count, so the model does not depend on the machine (I5).
    pub max_graph_read_files: usize,
    /// Most bytes the `uses` scan reads in one model (R79), counted from each
    /// blob's header before it is read, once for a blob that sits at many
    /// paths. A blob over `max_blob_bytes` is never read. Past it the scan stops
    /// reading and the graph says `uses_bytes`. Bytes read are never parsed
    /// unless the prefilter finds a name in them, and a parse is charged to
    /// `max_total_parse_bytes`. 0 reads none.
    pub max_graph_read_bytes: u64,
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
            max_glob_work: 1 << 33,
            max_total_parse_bytes: 8 * 1024 * 1024,
            max_index_records: 2_000_000,
            max_graph_read_files: 1_024,
            max_graph_read_bytes: 64 * 1024 * 1024,
        }
    }
}
