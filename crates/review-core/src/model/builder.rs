//! `build_model`: reads the diff, classifies each file and assembles the model.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use super::changed::{Changes, FileChanged, HunkRange, MAX_MODEL_LINKS, changed_symbols};
use super::classify::{Flag, classify_files, finish_config, hunk_flags, with_content_flags};
use super::clause_stage::{MdFile, claim_parse_budget, clause_graph, is_markdown_path, model_work};
use super::facts::{self, SideFacts};
use super::flags::{
    LockBaselineBudget, MAX_LOCK_BASELINE_BYTES, baseline_is_old, empty_baseline_flag,
    exact_into_lock, hunk_content_flags, is_cargo_lock, lock_baseline, lock_new_source,
    lock_not_compared, read_head_attrs,
};
use super::governs::{FilePaths, governs};
use super::graph::defines_edges;
use super::groups::{Meta, meta};
use super::items::{Item, MAX_MOVE_ITEMS, items, move_edges, pair_items};
use super::kinds::{self, Input, Relations};
use super::language::{Language, language_for_path, unsupported_language};
use super::moves::{Candidate, Side, candidate};
use super::rules::read_rule_sources;
use super::symbols::{self, Symbols};
use super::test_links::{CoverIn, TestInfo, cover, hunks_in_tests};
use super::whitespace::{byte_range, line_starts, whitespace_only};
use super::{
    ContentKind, Model, ModelFile, ModelHunk, NotAnalyzed, Reason, Revisions, Rules,
    SCHEMA_VERSION, analyzer_version, change_kind_of, is_binary, is_lfs_pointer,
};
use crate::changes::{entry_lies, mode_kind, validate};
use crate::linediff::LineHunk;
use crate::parse::{Limits, MAX_PARSE_SIDE_BYTES, Parsers};
use crate::{
    Error, FileChange, Options, Repo, Status, assign_ids, diff_lines, empty_hunk_file_identity,
    escape_text, file_changes, file_fingerprints, line_count, line_file_identity,
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn octal(mode: Option<u16>) -> Option<String> {
    mode.map(|m| format!("{m:o}"))
}

fn status_name(status: Status) -> &'static str {
    match status {
        Status::Added => "added",
        Status::Deleted => "deleted",
        Status::Modified => "modified",
        Status::Renamed => "renamed",
        Status::Copied => "copied",
        Status::TypeChange => "type_change",
    }
}

#[cfg(test)]
thread_local! {
    /// How many sides `facts::extract` ran on, on this thread: a blob pair seen
    /// again must not extract again.
    pub(crate) static EXTRACTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// A walk cap that replaces `facts::walk_cap` while it is `Some`, so a test
    /// can force `extract` to give up on a side.
    pub(crate) static WALK_CAP: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// A room for the changed-symbol links of a model that replaces
    /// `MAX_MODEL_LINKS` while it is `Some`, so a test can run it out.
    pub(crate) static MODEL_LINKS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// One entry for each side `symbols::collect` ran on, on this thread.
    pub(crate) static COLLECTED: std::cell::RefCell<Vec<Collected>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// What `symbols::collect` was given and found for one side: the room for
/// records, and `(definitions, records, cut)` when it found symbols.
#[cfg(test)]
pub(crate) type Collected = (usize, Option<(usize, usize, bool)>);

/// The most links the changed symbols of a model may have (R76). Tests can
/// replace it.
fn model_links() -> usize {
    #[cfg(test)]
    if let Some(cap) = MODEL_LINKS.with(|c| c.get()) {
        return cap;
    }
    MAX_MODEL_LINKS
}

/// The most nodes a walk of a side of `len` bytes may visit (R62). Tests can
/// replace it.
fn side_walk_cap(len: usize) -> u64 {
    #[cfg(test)]
    if let Some(cap) = WALK_CAP.with(|c| c.get()) {
        return cap;
    }
    facts::walk_cap(len)
}

/// The path that names a change: the new path, else the old one.
fn display_path(c: &FileChange) -> &[u8] {
    c.new_path
        .as_deref()
        .or(c.old_path.as_deref())
        .unwrap_or_default()
}

fn model_file(c: &FileChange) -> ModelFile {
    // Git scores a similarity from 0 to 60000. An exact rename has no score.
    let similarity_percent = match (c.status, c.similarity) {
        (Status::Renamed | Status::Copied, None) => Some(100),
        (Status::Renamed | Status::Copied, Some(score)) => Some((u32::from(score) * 100) / 60_000),
        _ => None,
    };
    ModelFile {
        status: status_name(c.status).to_owned(),
        old_path: c.old_path.as_deref().map(escape_text),
        new_path: c.new_path.as_deref().map(escape_text),
        old_path_bytes_hex: c.old_path.as_deref().map(hex),
        new_path_bytes_hex: c.new_path.as_deref().map(hex),
        old_mode: octal(c.old_mode),
        new_mode: octal(c.new_mode),
        old_oid: c.old_oid.map(|o| o.to_string()),
        new_oid: c.new_oid.map(|o| o.to_string()),
        similarity_percent,
        test_links: None,
    }
}

/// The bounds on work in one `build_model` call, and what it has reused.
///
/// * Line hunks are counted against `max_hunks` across the files, in path
///   order. After the first file that would pass the cap, every file that has
///   line changes degrades (ADR 0009).
/// * The bytes the line diff reads are counted against `max_total_diff_bytes`
///   (old plus new, when a pair is diffed). After the first pair that would
///   pass it, every file that has line changes degrades the same way, as
///   `diff_budget_exceeded` (R30).
/// * The lines the line diff reads are counted against `max_total_diff_lines`
///   (old plus new, counted by newline bytes, when a pair is diffed and before
///   the diff runs). After the first pair that would pass it, every file that
///   has line changes degrades as `diff_work_exceeded` (R36). The byte budget
///   is checked first, and a pair that passes it is not charged lines. Only one
///   of the three bounds is ever spent: once one is, nothing is diffed.
/// * The result for a pair of blob ids is kept, so paths that point at the same
///   two blobs are read and diffed once, and counted once.
/// * The bytes tree-sitter parses are counted against `max_total_parse_bytes`
///   (for each side the larger of its length and the bytes tree-sitter served
///   for it, once for each pair and language). After the first charge that
///   would pass it, every file that has a parse to make degrades as
///   `parse_budget_exceeded` (R56).
#[derive(Default)]
struct Work {
    hunks_used: usize,
    hunks_spent: bool,
    diff_bytes_used: u64,
    diff_spent: bool,
    diff_lines_used: u64,
    work_spent: bool,
    pairs: HashMap<PairKey, Rc<Pair>>,
    /// The `lockfile_new_source` answer of a blob renamed exactly into a
    /// `Cargo.lock` name, by blob id: it reads and parses the blob once.
    empty_baseline: HashMap<gix::ObjectId, bool>,
    /// The bytes parsed for those answers, against `MAX_LOCK_BASELINE_BYTES`.
    lock_budget: LockBaselineBudget,
    parse_used: u64,
    parse_spent: bool,
    parsers: Parsers,
    /// The parse reason of a pair in a language (`None`: it parsed), the first
    /// answer, reused when the pair comes again (R56). Only looked up, never
    /// walked, so its order reaches no output.
    parsed: HashMap<(PairKey, Language), Parsed>,
    /// How many move items the model has kept so far, against `MAX_MOVE_ITEMS`
    /// (R71), and whether any was dropped.
    items_used: usize,
    items_dropped: bool,
    /// The identifier records the symbol indexes of this model hold so far,
    /// against `Options::max_index_records` (R75).
    idents_used: usize,
    /// The (hunk, definition) links the changed symbols of this model hold so
    /// far, against `MAX_MODEL_LINKS` (R76).
    links_used: usize,
    /// Some pair had a side whose symbol walk failed (R81, `symbols_walk`).
    symbols_walk: bool,
}

/// What the parse of a pair in a language gave: its reason (`None`: both sides
/// parsed) and, when every side parsed clean and had facts, what the facts prove
/// about each line hunk of the pair (R62), and the items of each side that parsed
/// clean. The proofs are a function of the pair
/// and the language, so every path that holds the pair shares them.
#[derive(Clone, Default)]
struct Parsed {
    reason: Option<Reason>,
    proofs: Option<Rc<Vec<Proof>>>,
    /// The move items of the pair (R71), found in the facts of each side that
    /// parsed clean, whatever the other side did.
    /// Their `file` is 0 and their `hunk` is the index in the pair's own hunks:
    /// a path sets both. At most the room the model had left when the pair was
    /// first parsed.
    items: Option<Rc<Vec<Item>>>,
    /// Items of the pair were dropped to fit that room.
    items_cut: bool,
    /// The symbols of each side that parsed clean and whose walk finished (R75),
    /// from the same parse as the facts (R62). Read by the changed-symbol stage
    /// (R76).
    old_symbols: Option<Rc<Symbols>>,
    new_symbols: Option<Rc<Symbols>>,
    /// The definitions the hunks of the pair change (R76), for the file numbers
    /// of the pair's own hunks. A function of the pair and the language, so
    /// every path that holds the pair shares it.
    changed: Option<Rc<Changes>>,
    /// A side that parsed clean has no symbols because its walk passed the cap:
    /// `graph.incomplete` gets `symbols_walk` (R81).
    symbols_walk: bool,
    /// An index was cut at the record cap: `uses_records` when the model has a
    /// changed name (R78).
    idents_cut: bool,
}

/// What the facts proved about one line hunk of a pair.
struct Proof {
    /// R63: the tokens on both sides are equal. Rust only.
    ws: bool,
    /// R64: the hunk is a move candidate.
    cand: Option<Candidate>,
}

/// The blob ids of the two sides of a file, either of which may be absent.
type PairKey = (Option<gix::ObjectId>, Option<gix::ObjectId>);

/// What reading and diffing the two blobs of a pair gives. A function of the
/// two ids only, so it is the same for every path that holds the pair.
struct Pair {
    /// Binary or an LFS pointer: not diffed.
    skip: Option<Reason>,
    non_utf8: bool,
    /// The two sides hold the same bytes.
    equal: bool,
    /// The bytes and hunks, kept only for a pair that was diffed.
    diffed: Option<Diffed>,
}

struct Diffed {
    old: Rc<Vec<u8>>,
    new: Rc<Vec<u8>>,
    hunks: Vec<LineHunk>,
    /// The flags each hunk gets from its added lines (R48, R49). A function of
    /// the pair, so every path that holds the pair shares it.
    flags: Vec<Vec<Flag>>,
    /// Whether the new `Cargo.lock` has a source the baseline lacks (R50),
    /// worked out once for each baseline: `[0]` is none (the old path is not a
    /// `Cargo.lock` name), `[1]` is the old blob.
    lock_new_source: [std::cell::OnceCell<bool>; 2],
    /// The group facts (R65) of each hunk, worked out when a path first has an
    /// eligible hunk. The `file` of each is 0: a path sets its own. Hashing is
    /// then done once for a pair seen under many paths.
    metas: std::cell::OnceCell<Vec<Meta>>,
}

impl Diffed {
    fn metas(&self) -> &[Meta] {
        self.metas.get_or_init(|| {
            let (old_starts, new_starts) = (line_starts(&self.old), line_starts(&self.new));
            self.hunks
                .iter()
                .map(|h| {
                    let removed = byte_range(&old_starts, self.old.len(), h.old_start, h.old_len);
                    let added = byte_range(&new_starts, self.new.len(), h.new_start, h.new_len);
                    meta(
                        self.old.get(removed).unwrap_or_default(),
                        h.old_len,
                        self.new.get(added).unwrap_or_default(),
                        h.new_len,
                        0,
                    )
                })
                .collect()
        })
    }
}

/// What the engine knows about one file: its bytes (when diffed), its line
/// hunks (when analyzed) and the reasons it is not fully analyzed.
struct Unit {
    old: Rc<Vec<u8>>,
    new: Rc<Vec<u8>>,
    hunks: Vec<LineHunk>,
    reasons: Vec<Reason>,
    /// The content flags of each of `hunks`, in order.
    flags: Vec<Vec<Flag>>,
    /// The new `Cargo.lock` has a source the old lacks: every hunk gets the
    /// flag.
    lock_new_source: bool,
    /// The pair this unit was cut from, when it has line hunks: it holds the
    /// group facts that the pair shares across paths.
    pair: Option<Rc<Pair>>,
}

impl Unit {
    fn skipped(reason: Reason) -> Unit {
        Unit {
            old: Rc::default(),
            new: Rc::default(),
            hunks: Vec::new(),
            reasons: vec![reason],
            flags: Vec::new(),
            lock_new_source: false,
            pair: None,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many line diffs `analyze` ran on this thread, and how many blobs it
    /// read for them. Tests use these to show a bound on work without timing.
    pub(crate) static DIFF_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static BLOB_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `diff_lines`, counted in tests.
fn diff(old: &[u8], new: &[u8]) -> Vec<LineHunk> {
    #[cfg(test)]
    DIFF_CALLS.with(|c| c.set(c.get() + 1));
    diff_lines(old, new)
}

/// Reads, classifies and diffs one pair of blobs, or finds it done already.
fn pair_for(
    repo: &Repo,
    c: &FileChange,
    opts: &Options,
    work: &mut Work,
) -> Result<Rc<Pair>, Error> {
    let key = (c.old_oid, c.new_oid);
    if let Some(done) = work.pairs.get(&key) {
        return Ok(Rc::clone(done));
    }
    let read = |id: Option<gix::ObjectId>| match id {
        Some(id) => {
            #[cfg(test)]
            BLOB_READS.with(|c| c.set(c.get() + 1));
            repo.read_blob(id)
        }
        None => Ok(Vec::new()),
    };
    // The same blob on both sides (an exact rename, a mode-only change) is
    // read once. It is classified like any pair, and never diffed (R33).
    let same = c.old_oid.is_some() && c.old_oid == c.new_oid;
    let old = read(c.old_oid)?;
    let new = if same { Vec::new() } else { read(c.new_oid)? };
    let new_ref: &[u8] = if same { &old } else { &new };
    let mut pair = Pair {
        skip: None,
        non_utf8: false,
        equal: same || old == new,
        diffed: None,
    };
    if is_binary(&old) || is_binary(new_ref) {
        pair.skip = Some(Reason::Binary);
    } else if is_lfs_pointer(&old) || is_lfs_pointer(new_ref) {
        pair.skip = Some(Reason::LfsPointer);
    } else {
        // Text with a byte that is not UTF-8 still gets a line diff: it is
        // listed, not hidden.
        pair.non_utf8 = std::str::from_utf8(&old).is_err() || std::str::from_utf8(new_ref).is_err();
        // Equal bytes (a pure rename, a mode change) have no line changes and
        // need no diff. After any bound is spent nothing is diffed. A pair is
        // charged only when it is diffed: the bytes first, and if they fit, the
        // lines, both before the diff runs.
        if !pair.equal && !work.hunks_spent && !work.diff_spent && !work.work_spent {
            let bytes = (old.len() as u64).saturating_add(new.len() as u64);
            let lines = line_count(&old).saturating_add(line_count(&new));
            if work.diff_bytes_used.saturating_add(bytes) > opts.max_total_diff_bytes {
                work.diff_spent = true;
            } else if work.diff_lines_used.saturating_add(lines) > opts.max_total_diff_lines {
                work.work_spent = true;
            } else {
                work.diff_bytes_used += bytes;
                work.diff_lines_used += lines;
                let hunks = diff(&old, &new);
                let flags = hunk_content_flags(&new, &hunks);
                pair.diffed = Some(Diffed {
                    old: Rc::new(old),
                    new: Rc::new(new),
                    hunks,
                    flags,
                    lock_new_source: Default::default(),
                    metas: Default::default(),
                });
            }
        }
    }
    let pair = Rc::new(pair);
    work.pairs.insert(key, Rc::clone(&pair));
    Ok(pair)
}

/// Classifies one file. A gitlink is decided by mode, before any object is
/// looked up (its id is not in the object store). An entry whose object is not
/// the kind its mode names is `bad_object`, decided from the object header
/// before anything is read (R34). A symlink is decided by mode after that. Sizes
/// come from the object header, before a blob is read. Two ids that are the
/// same blob (a mode-only change, an exact rename) are read once and classified
/// like any pair, and never diffed (R30, R33).
fn analyze(repo: &Repo, c: &FileChange, opts: &Options, work: &mut Work) -> Result<Unit, Error> {
    let mut unit = analyze_unit(repo, c, opts, work)?;
    let (old_path, new_path) = (c.old_path.as_deref(), c.new_path.as_deref());
    if exact_into_lock(old_path, new_path, &c.old_oid, &c.new_oid)
        && let Some(id) = c.new_oid
    {
        // The content is unchanged, so nothing was compared, and the baseline is
        // empty (R50). A blob the analysis did not read counts as unprovable.
        // A binary blob and a pointer were read, so they are read again here and
        // charged to the budget, and `empty_baseline_flag` flags them unparsed.
        let skipped = unit.reasons.iter().any(|r| {
            matches!(
                r,
                Reason::Submodule | Reason::Symlink | Reason::TooLarge | Reason::BadObject
            )
        });
        unit.lock_new_source = if skipped {
            true
        } else if let Some(&done) = work.empty_baseline.get(&id) {
            done
        } else {
            // A blob that would pass the budget is not read: the tool cannot
            // prove there is no source in it, so it flags.
            let flag = if work.lock_budget.fits(repo.blob_size(id)?) {
                empty_baseline_flag(&mut work.lock_budget, Some(&repo.read_blob(id)?))
            } else {
                true
            };
            work.empty_baseline.insert(id, flag);
            flag
        };
    }
    Ok(unit)
}

/// `analyze` without the lockfile answer for a rename into the lockfile's name.
fn analyze_unit(
    repo: &Repo,
    c: &FileChange,
    opts: &Options,
    work: &mut Work,
) -> Result<Unit, Error> {
    use gix::objs::tree::EntryKind::{Commit, Link};
    // An entry that lies about its object is never read (R34). This comes first,
    // before the mode is taken for a submodule or a symlink: the lie is read by
    // the type bits, as the tree walk reads it, so 040755 that names a blob is
    // a lie and not a gitlink. A symlink entry that names a tree is a lie too.
    for (mode, oid) in [(c.old_mode, c.old_oid), (c.new_mode, c.new_oid)] {
        if let (Some(mode), Some(oid)) = (mode, oid)
            && entry_lies(repo, mode, oid)?
        {
            return Ok(Unit::skipped(Reason::BadObject));
        }
    }
    let kinds = [c.old_mode, c.new_mode].map(|m| m.map(mode_kind));
    if kinds.contains(&Some(Commit)) {
        return Ok(Unit::skipped(Reason::Submodule));
    }
    if kinds.contains(&Some(Link)) {
        return Ok(Unit::skipped(Reason::Symlink));
    }
    let ids = [c.old_oid, c.new_oid];
    for id in ids.into_iter().flatten() {
        if repo.blob_size(id)? > opts.max_blob_bytes {
            return Ok(Unit::skipped(Reason::TooLarge));
        }
    }
    let unchanged = Unit {
        old: Rc::default(),
        new: Rc::default(),
        hunks: Vec::new(),
        reasons: Vec::new(),
        flags: Vec::new(),
        lock_new_source: false,
        pair: None,
    };
    let pair = pair_for(repo, c, opts, work)?;
    if let Some(reason) = pair.skip {
        return Ok(Unit::skipped(reason));
    }
    let mut reasons = Vec::new();
    if pair.non_utf8 {
        reasons.push(Reason::NonUtf8);
    }
    if pair.equal {
        return Ok(Unit {
            reasons,
            ..unchanged
        });
    }
    // The hunk cap is checked first, as before the budget existed, then the
    // diff budget, then the line bound (R36). Each stays spent for every later
    // file, and only one of them is ever spent.
    if work.hunks_spent {
        reasons.push(Reason::HunkCapExceeded);
        return Ok(Unit {
            reasons,
            ..unchanged
        });
    }
    // `diff_spent` is not tested here: `pair_for` sets `work_spent` only while
    // `diff_spent` is false and sets `diff_spent` only while `work_spent` is
    // false, and neither is set once either is, so the two are never both true
    // (one bound is spent at a time, R36).
    if work.work_spent {
        reasons.push(Reason::DiffWorkExceeded);
        return Ok(Unit {
            reasons,
            ..unchanged
        });
    }
    let Some(diffed) = pair.diffed.as_ref().filter(|_| !work.diff_spent) else {
        reasons.push(Reason::DiffBudgetExceeded);
        return Ok(Unit {
            reasons,
            ..unchanged
        });
    };
    if work.hunks_used.saturating_add(diffed.hunks.len()) > opts.max_hunks {
        work.hunks_spent = true;
        reasons.push(Reason::HunkCapExceeded);
        return Ok(Unit {
            reasons,
            ..unchanged
        });
    }
    work.hunks_used += diffed.hunks.len();
    let is_lock = c.new_path.as_deref().is_some_and(is_cargo_lock);
    // The baseline is the old blob only for a case-only rename in place (R53).
    let old_is_lock = baseline_is_old(c.old_path.as_deref(), c.new_path.as_deref());
    let lock_new_source = is_lock
        && *diffed.lock_new_source[usize::from(old_is_lock)].get_or_init(|| {
            lock_new_source(
                lock_baseline(c.old_path.as_deref(), c.new_path.as_deref(), &diffed.old),
                &diffed.new,
            )
        });
    Ok(Unit {
        old: Rc::clone(&diffed.old),
        new: Rc::clone(&diffed.new),
        hunks: diffed.hunks.clone(),
        reasons,
        flags: diffed.flags.clone(),
        lock_new_source,
        pair: Some(Rc::clone(&pair)),
    })
}

/// The parse reason of a file, if it has one (R55 to R58): `unsupported_language`
/// for a `code` or `test` file with no grammar, else the verdict of parsing its
/// old side and then its new side, which stops at the first side that is not
/// clean. Only a file with line hunks, as UTF-8, is looked at, so a degraded
/// file, a binary file, a pointer, a symlink and a non-UTF-8 file never are. A
/// `generated` file and a lockfile are labels and are never parsed (R57). The
/// language is by the new path, the old one for a deleted file.
///
/// Each side of a pair of blobs is charged the larger of its length and the
/// bytes served for it, once for each language (R56). Before a side is parsed
/// its length is checked against the budget that is left: if it does not fit,
/// the file is `parse_budget_exceeded` (even if the side before it was clean) and
/// so is every later file, and nothing more is parsed. After a side, the charge
/// is topped up to the bytes served; if that passes the budget the side keeps its
/// verdict and the budget is spent for the next side and every later file. So one
/// file overshoots by at most one side's cap. The first answer of a pair in a
/// language is reused.
///
/// The facts of each side are read inside the same parse (R62), so the charge is
/// the same with them. The old side's facts are kept while the new side is
/// parsed. If every side that exists parsed clean and has facts, the proofs of
/// each line hunk are worked out (R63, R64), and each side that parsed clean
/// gives its move items on its own (R71). The facts and line starts are
/// dropped when this returns. A side whose walk passed the cap has no facts: the
/// file has no proofs, and no reason.
fn parse_reason(
    c: &FileChange,
    unit: &Unit,
    kind: ContentKind,
    opts: &Options,
    work: &mut Work,
) -> Parsed {
    if unit.hunks.is_empty() || unit.reasons.contains(&Reason::NonUtf8) {
        return Parsed::default();
    }
    let lang = language_for_path(display_path(c));
    if unsupported_language(kind, lang, true) {
        return Parsed {
            reason: Some(Reason::UnsupportedLanguage),
            ..Parsed::default()
        };
    }
    let Some(lang) =
        lang.filter(|_| !matches!(kind, ContentKind::Generated | ContentKind::Lockfile))
    else {
        return Parsed::default();
    };
    let key = ((c.old_oid, c.new_oid), lang);
    if let Some(done) = work.parsed.get(&key) {
        return done.clone();
    }
    // `(is the old side, its bytes)`. The old side comes first.
    let sides: Vec<(bool, &[u8])> = [(c.old_oid, true, &unit.old), (c.new_oid, false, &unit.new)]
        .into_iter()
        .filter_map(|(oid, old, bytes)| oid.map(|_| (old, bytes.as_slice())))
        .collect();
    // The old side comes first (R55), and a side that is not clean ends the file.
    // Before each side, its length is checked against what is left of the
    // budget, so one file overshoots by at most one side's cap (F3). A side over
    // the parse cap is never parsed and costs no charge (F4): the file is
    // `parse_budget_exceeded` without that side counting against the budget,
    // which is for work.
    let mut answer = None;
    let (mut old_facts, mut new_facts): (Option<SideFacts>, Option<SideFacts>) = (None, None);
    let (mut old_symbols, mut new_symbols) = (None, None);
    let (mut symbols_walk, mut idents_cut) = (false, false);
    let mut all_facts = true;
    for (is_old, side) in sides {
        let len = side.len() as u64;
        if side.len() > MAX_PARSE_SIDE_BYTES {
            answer = Some(Reason::ParseBudgetExceeded);
            break;
        }
        // A side with nothing in it costs nothing, and the file is refused only
        // if the budget was spent before it.
        if work.parse_spent || work.parse_used.saturating_add(len) > opts.max_total_parse_bytes {
            work.parse_spent = true;
            answer = Some(Reason::ParseBudgetExceeded);
            break;
        }
        // The side is charged the larger of its length and the bytes the lexer
        // served for it (R56): the length now, and the rest after the parse. If
        // that passes the budget the side keeps its verdict, and the next side
        // and every later file are refused.
        work.parse_used += len;
        // What is left of the model's identifier records (R75).
        let room = opts.max_index_records.saturating_sub(work.idents_used);
        let (verdict, counters, got) =
            work.parsers
                .parse_with(lang, side, Limits::DEFAULT, |tree| {
                    #[cfg(test)]
                    EXTRACTS.with(|c| c.set(c.get() + 1));
                    let cap = side_walk_cap(side.len());
                    let syms = symbols::collect(lang, tree, side, cap, room);
                    #[cfg(test)]
                    COLLECTED.with(|c| {
                        let seen = syms
                            .as_ref()
                            .map(|(s, cut)| (s.defs.len(), s.idents.len(), *cut));
                        c.borrow_mut().push((room, seen));
                    });
                    (facts::extract(lang, tree, side, cap), syms)
                });
        work.parse_used = work
            .parse_used
            .saturating_add(counters.served.saturating_sub(len));
        if work.parse_used > opts.max_total_parse_bytes {
            work.parse_spent = true;
        }
        if let Some(reason) = verdict.reason() {
            answer = Some(reason);
            break;
        }
        // The verdict is clean here, so the closure ran.
        let (got, syms) = got.unwrap_or_default();
        all_facts &= got.is_some();
        symbols_walk |= syms.is_none();
        let syms = syms.map(|(s, cut)| {
            idents_cut |= cut;
            work.idents_used = work.idents_used.saturating_add(s.idents.len());
            Rc::new(s)
        });
        if is_old {
            old_facts = got;
            old_symbols = syms;
        } else {
            new_facts = got;
            new_symbols = syms;
        }
    }
    // The proofs need every side that exists to have parsed clean (R62). The
    // items do not: an item is read from a side that parsed clean on its own
    // (R71), so a clean old side keeps its items when the new side has a syntax
    // error, and a twin that was removed in it is counted.
    let proofs = (answer.is_none() && all_facts)
        .then(|| Rc::new(prove(lang, unit, old_facts.as_ref(), new_facts.as_ref())));
    let (items, items_cut) = if old_facts.is_some() || new_facts.is_some() {
        let mut items = side_items(lang, unit, old_facts.as_ref(), new_facts.as_ref());
        // Keep no more than the model has room for: the rest is never read.
        let room = MAX_MOVE_ITEMS.saturating_sub(work.items_used);
        let cut = items.len() > room;
        items.truncate(room);
        (Some(Rc::new(items)), cut)
    } else {
        (None, false)
    };
    // The links are charged once for a pair, when it is first parsed: paths
    // that hold it share the result.
    let changed = (old_symbols.is_some() || new_symbols.is_some()).then(|| {
        let got = changed_symbols(
            lang,
            old_symbols.as_deref(),
            new_symbols.as_deref(),
            &unit.old,
            &unit.new,
            &hunk_ranges(unit),
            model_links().saturating_sub(work.links_used),
        );
        work.links_used = work.links_used.saturating_add(got.links());
        Rc::new(got)
    });
    let parsed = Parsed {
        reason: answer,
        proofs,
        items,
        items_cut,
        old_symbols,
        new_symbols,
        changed,
        symbols_walk,
        idents_cut,
    };
    work.parsed.insert(key, parsed.clone());
    parsed
}

/// The line ranges of each hunk of `unit`, for the changed symbols (R76).
fn hunk_ranges(unit: &Unit) -> Vec<HunkRange> {
    let to = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
    unit.hunks
        .iter()
        .enumerate()
        .map(|(i, h)| HunkRange {
            index: to(i),
            old_start: to(h.old_start),
            old_len: to(h.old_len),
            new_start: to(h.new_start),
            new_len: to(h.new_len),
        })
        .collect()
}

/// The `(hunk, first line, line count)` of each hunk of `unit` that has lines on
/// a side, for `items`.
fn side_ranges(unit: &Unit, old: bool) -> Vec<(u32, u32, u32)> {
    unit.hunks
        .iter()
        .enumerate()
        .filter_map(|(i, h)| {
            let (start, len) = if old {
                (h.old_start, h.old_len)
            } else {
                (h.new_start, h.new_len)
            };
            if len == 0 {
                return None;
            }
            Some((
                u32::try_from(i).ok()?,
                u32::try_from(start).ok()?,
                u32::try_from(len).ok()?,
            ))
        })
        .collect()
}

/// The move items of the sides that have facts (R71), removed ones from the old
/// side and added ones from the new. Each side stands on its own: the other
/// side may be missing, unparsed or over a limit. The line starts live only for
/// this call.
fn side_items(
    lang: Language,
    unit: &Unit,
    old: Option<&SideFacts>,
    new: Option<&SideFacts>,
) -> Vec<Item> {
    let mut found = Vec::new();
    if let Some(f) = old {
        let starts = line_starts(&unit.old);
        let ranges = side_ranges(unit, true);
        found.extend(items(
            lang,
            Side::Removed,
            f,
            &unit.old,
            &starts,
            0,
            &ranges,
        ));
    }
    if let Some(f) = new {
        let starts = line_starts(&unit.new);
        let ranges = side_ranges(unit, false);
        found.extend(items(lang, Side::Added, f, &unit.new, &starts, 0, &ranges));
    }
    found
}

/// What the facts of the sides prove about each line hunk of `unit` (R63, R64).
/// `old` and `new` are the facts of the sides that exist. `whitespace_only`
/// needs both sides and Rust; a candidate needs the side the hunk is on. The
/// line starts live only for this call.
fn prove(
    lang: Language,
    unit: &Unit,
    old: Option<&SideFacts>,
    new: Option<&SideFacts>,
) -> Vec<Proof> {
    let old_starts = old.map(|_| line_starts(&unit.old));
    let new_starts = new.map(|_| line_starts(&unit.new));
    unit.hunks
        .iter()
        .map(|h| {
            let ws = lang == Language::Rust
                && matches!(
                    (old, &old_starts, new, &new_starts),
                    (Some(o), Some(os), Some(n), Some(ns))
                        if whitespace_only(o, &unit.old, os, n, &unit.new, ns, h)
                );
            let cand = if h.old_len > 0 && h.new_len == 0 {
                old.zip(old_starts.as_deref())
                    .and_then(|(f, starts)| candidate(lang, Side::Removed, f, &unit.old, starts, h))
            } else if h.new_len > 0 && h.old_len == 0 {
                new.zip(new_starts.as_deref())
                    .and_then(|(f, starts)| candidate(lang, Side::Added, f, &unit.new, starts, h))
            } else {
                None
            };
            Proof { ws, cand }
        })
        .collect()
}

/// Builds the model of `base..head`: the diff from the merge base of the two
/// to `head`, with the rules read from the commit `rules` names.
///
/// * `rules: None` reads the rules from the commit `base` resolves to, and the
///   model says `rules.explicit = false`. `Some(spec)` resolves `spec` and says
///   `explicit = true` (ADR 0010). In M0b the rules are one commit.
/// * The options are validated first (R19).
/// * Every file is in exactly one place: a file with line changes yields its
///   line hunks, and any other file (no line changes, or not analyzed) yields
///   one hunk of no lines (R3). A file that is not fully analyzed is also in
///   `not_analyzed` with a reason.
/// * Nothing in the repository is executed, and no network is used.
pub fn build_model(
    repo_path: &Path,
    base: &str,
    head: &str,
    rules: Option<&str>,
    opts: &Options,
) -> Result<Model, Error> {
    build_model_with_lock_cap(repo_path, base, head, rules, opts, MAX_LOCK_BASELINE_BYTES)
}

/// `build_model` with the budget of the exact-rename baseline given, so a
/// test can show the bound with small blobs. The one place the cap is set.
pub(crate) fn build_model_with_lock_cap(
    repo_path: &Path,
    base: &str,
    head: &str,
    rules: Option<&str>,
    opts: &Options,
    lock_cap: u64,
) -> Result<Model, Error> {
    build_model_inner(repo_path, base, head, rules, opts, lock_cap).map(|(model, _)| model)
}

/// `build_model` and the relations the labels were made from, for the M1.5
/// edges (not serialized).
pub(crate) fn build_model_inner(
    repo_path: &Path,
    base: &str,
    head: &str,
    rules: Option<&str>,
    opts: &Options,
    lock_cap: u64,
) -> Result<(Model, Relations), Error> {
    validate(opts)?;
    let repo = Repo::open(repo_path)?;
    let base_id = repo.resolve_commit(base)?;
    let head_id = repo.resolve_commit(head)?;
    let rules_id = match rules {
        Some(spec) => repo.resolve_commit(spec)?,
        None => base_id,
    };
    let merge_base = repo.merge_base(base_id, head_id)?;

    let mut not_analyzed: Vec<(Vec<u8>, Reason, usize)> = Vec::new();
    let sources = read_rule_sources(&repo, rules_id, base_id, merge_base, rules.is_some(), opts)?;

    let (changes, stats) = file_changes(&repo, merge_base, head_id, opts)?;
    // Tier and flags are decided per file, in file order, before the hunks (R44).
    let attrs = read_head_attrs(&repo, head_id, opts);
    let classified = classify_files(
        &sources.rules,
        &attrs,
        opts.max_glob_work,
        changes
            .iter()
            .map(|c| (c.old_path.as_deref(), c.new_path.as_deref())),
    );
    let mut config = sources.config;
    let config_error = finish_config(&mut config, classified.work_exceeded);
    let mut files = Vec::with_capacity(changes.len());
    let mut hunks = Vec::new();
    // What the engine proved about each hunk, in the order of `hunks` (R61 to R66).
    let mut inputs: Vec<Input> = Vec::new();
    // The removed and added items of every parsed file, for `moved_from` (R71).
    let mut move_items: Vec<Item> = Vec::new();
    // The changed symbols of each file that has any (R76), for the nodes.
    let mut changed_files: Vec<FileChanged> = Vec::new();
    // The in-file test facts of each Rust file (R84), by file index, for the
    // test-links stage.
    let mut test_infos: Vec<Option<TestInfo>> = Vec::with_capacity(changes.len());
    // Whether each file has the content it had (a mode change or an exact
    // rename). Its head content is scanned like an unchanged file (R79).
    let mut same_content: Vec<bool> = Vec::with_capacity(changes.len());
    // The changed governance Markdown files, for the clause stage (M3.1).
    let mut md_files: Vec<MdFile> = Vec::new();
    let mut work = Work {
        lock_budget: LockBaselineBudget::new(lock_cap),
        parsers: Parsers::new(),
        ..Work::default()
    };
    for (index, c) in changes.iter().enumerate() {
        let unit = analyze(&repo, c, opts, &mut work)?;
        for reason in &unit.reasons {
            not_analyzed.push((display_path(c).to_vec(), *reason, index));
        }
        let non_utf8 = unit.reasons.contains(&Reason::NonUtf8);
        // A note: the file keeps its line hunks (R59).
        let parsed = parse_reason(
            c,
            &unit,
            classified.files[index].content_kind,
            opts,
            &mut work,
        );
        if let Some(reason) = parsed.reason {
            not_analyzed.push((display_path(c).to_vec(), reason, index));
        }
        work.symbols_walk |= parsed.symbols_walk;
        // The rename search was cut short: an added or deleted file may be the
        // other half of a rename that was not found.
        if stats.rename_limit_exceeded && matches!(c.status, Status::Added | Status::Deleted) {
            not_analyzed.push((display_path(c).to_vec(), Reason::RenameLimitExceeded, index));
        }

        let file = model_file(c);
        let zero_line = unit.hunks.is_empty();
        // The content is the same on both sides: both blobs exist and are equal
        // (a mode change or an exact rename). A file with no hunks for another
        // reason (binary, over a cap, unreadable) and different blobs did change,
        // and stays a changed path. An equal-blob file that is not analyzed
        // (binary, not UTF-8, over a cap) is a candidate too, so the scan reports
        // the gap with its usual code, as for the same file untouched (G3). A
        // symlink that became a file with the same blob is a type change and
        // stays out: at the base it was not code. A rename that changes the
        // language by path (R54) is not the same content either: the text was not
        // Rust or Python at the base (G2). Two tests are not needed. `parse_reason`
        // returns no reason for a unit with no hunks, which `zero_line` says. And
        // every `FileChange` has an old or a new id, so equal ids are both there.
        same_content.push(
            zero_line
                && !unit.reasons.contains(&Reason::Symlink)
                && c.old_oid == c.new_oid
                && c.old_path.as_deref().and_then(language_for_path)
                    == c.new_path.as_deref().and_then(language_for_path),
        );
        // A `Cargo.lock` that was not compared is flagged too (R50).
        let lock_flag = unit.lock_new_source
            || (zero_line && lock_not_compared(c.new_path.as_deref(), &c.old_oid, &c.new_oid));
        let content_flags = unit.flags;
        let pair = unit.pair;
        let modes = (c.old_mode.map(u32::from), c.new_mode.map(u32::from));
        let (line_hunks, identity, old, new) = if zero_line {
            // No lines: the oids tell the versions apart (R5), and the
            // fingerprint reads no content.
            let identity = empty_hunk_file_identity(
                modes.0,
                modes.1,
                c.old_oid.map(|o| o.to_string()).as_deref(),
                c.new_oid.map(|o| o.to_string()).as_deref(),
            );
            let none = LineHunk {
                old_start: 0,
                old_len: 0,
                new_start: 0,
                new_len: 0,
            };
            (vec![none], identity, Rc::default(), Rc::default())
        } else {
            let identity = line_file_identity(modes.0, modes.1);
            (unit.hunks, identity, unit.old, unit.new)
        };
        let fingerprints = file_fingerprints(
            &old,
            &new,
            &line_hunks,
            c.old_path.as_deref(),
            c.new_path.as_deref(),
            &identity,
        );
        let ids = assign_ids(&fingerprints);
        // A governance Markdown file with line hunks and UTF-8 text is read by
        // the clause stage (M3.1). Both gates read the path the content kind
        // was decided by.
        if !zero_line
            && !non_utf8
            && classified.files[index].content_kind == ContentKind::Governance
            && is_markdown_path(display_path(c))
        {
            // The sides are charged to the parse budget here, in file order, as
            // tree-sitter sides are (R56): a spent budget refuses every later
            // file, whatever its language.
            let lens = [c.old_oid.map(|_| old.len()), c.new_oid.map(|_| new.len())];
            match claim_parse_budget(
                lens,
                opts.max_total_parse_bytes,
                &mut work.parse_used,
                &mut work.parse_spent,
            ) {
                Some(reason) => not_analyzed.push((display_path(c).to_vec(), reason, index)),
                None => md_files.push(MdFile {
                    file: index,
                    hunk_base: hunks.len(),
                    hunk_len: line_hunks.len(),
                    old: c.old_oid.map(|_| Rc::clone(&old)),
                    new: c.new_oid.map(|_| Rc::clone(&new)),
                }),
            }
        }
        // The move items of the file (R71), in file order: their hunk numbers
        // become model-wide and their file the index. A file that is not parsed
        // clean has none. Past `MAX_MOVE_ITEMS` the rest are dropped and the
        // graph says so.
        if let Some(found) = parsed.items.as_ref().filter(|_| !zero_line) {
            let room = MAX_MOVE_ITEMS.saturating_sub(work.items_used);
            let take = found.len().min(room);
            work.items_dropped |= parsed.items_cut || take < found.len();
            work.items_used += take;
            let (file_index, hunk_base) = (
                u32::try_from(index).unwrap_or(u32::MAX),
                u32::try_from(hunks.len()).unwrap_or(u32::MAX),
            );
            move_items.extend(found.iter().take(take).map(|it| Item {
                file: file_index,
                hunk: it.hunk.saturating_add(hunk_base),
                ..*it
            }));
        }
        // The changed symbols of the file (R76): its own hunk numbers, and the
        // model's number of its first hunk.
        // A file whose head side has identifiers is kept too: its uses of a
        // changed name are edges (R78).
        let has_idents = parsed
            .new_symbols
            .as_ref()
            .is_some_and(|s| !s.idents.is_empty());
        if let Some(changes) = parsed.changed.as_ref().filter(|c| {
            !zero_line
                && (!c.changed.is_empty()
                    || c.cut
                    || c.names_skipped
                    || has_idents
                    || parsed.idents_cut)
        }) {
            changed_files.extend(language_for_path(display_path(c)).map(|lang| FileChanged {
                file: u32::try_from(index).unwrap_or(u32::MAX),
                hunk_base: u32::try_from(hunks.len()).unwrap_or(u32::MAX),
                lang,
                changes: Rc::clone(changes),
                old_symbols: parsed.old_symbols.clone(),
                new_symbols: parsed.new_symbols.clone(),
                old_src: Rc::clone(&old),
                new_src: Rc::clone(&new),
                idents_cut: parsed.idents_cut,
            }));
        }
        // The tests inside a Rust file (R84): which of its hunks lie wholly in
        // a test range of the head side. A file with no test range has none.
        test_infos.push(
            (!zero_line && language_for_path(display_path(c)) == Some(Language::Rust))
                .then(|| match parsed.new_symbols.as_deref() {
                    Some(s) if !s.test_ranges.is_empty() || s.test_ranges_cut => Some(TestInfo {
                        ranges: !s.test_ranges.is_empty(),
                        cut: s.test_ranges_cut,
                        inside: hunks_in_tests(&new, &s.test_ranges, &line_hunks),
                    }),
                    // The walk of the head side failed (`symbols_walk`): the
                    // test ranges are unknown, which is a cut.
                    None if parsed.symbols_walk => Some(TestInfo {
                        ranges: false,
                        cut: true,
                        inside: Vec::new(),
                    }),
                    _ => None,
                })
                .flatten(),
        );
        for (j, ((h, fingerprint), id)) in line_hunks.iter().zip(fingerprints).zip(ids).enumerate()
        {
            let mut extra = content_flags.get(j).cloned().unwrap_or_default();
            if lock_flag {
                extra.push(Flag::LockfileNewSource);
            }
            let flags =
                with_content_flags(hunk_flags(&classified.files[index], config_error), &extra);
            // A hunk of no lines has no proof and no group facts (R61).
            let has_lines = !zero_line;
            let eligible = kinds::eligible(classified.files[index].tier, &flags, &file);
            let proof = parsed
                .proofs
                .as_ref()
                .and_then(|p| p.get(j))
                .filter(|_| has_lines);
            let meta = pair
                .as_ref()
                .and_then(|p| p.diffed.as_ref())
                .filter(|_| has_lines && eligible)
                .and_then(|d| d.metas().get(j))
                .map(|m| Meta {
                    file: u32::try_from(index).unwrap_or(u32::MAX),
                    ..m.clone()
                });
            inputs.push(Input {
                eligible,
                has_lines,
                ws: proof.is_some_and(|p| p.ws),
                cand: proof.and_then(|p| p.cand.clone()),
                meta,
            });
            hunks.push(ModelHunk {
                id,
                fingerprint,
                file: index,
                old_start: h.old_start,
                old_len: h.old_len,
                new_start: h.new_start,
                new_len: h.new_len,
                change_kind: change_kind_of(&file, zero_line),
                content_kind: classified.files[index].content_kind,
                tier: classified.files[index].tier,
                flags,
                confidence_milli: None,
            });
        }
        files.push(file);
    }

    // Whether a file has a reason in `not_analyzed`: such a file has no test_links
    // (R83). The reasons of the clause stage come later and change no test link:
    // a Markdown file is never a source file.
    let mut has_reason = vec![false; files.len()];
    for (_, _, i) in &not_analyzed {
        if let Some(flag) = has_reason.get_mut(*i) {
            *flag = true;
        }
    }

    // The labels come last: a move needs every hunk of the model (R64).
    let mut relations = kinds::label(&mut hunks, &inputs);
    relations.changed = changed_files;
    let mut edges = super::graph::group_edges(&relations.groups, &hunks, &files);
    // Past `MAX_MOVE_ITEMS` the items kept are a prefix in file order, and the
    // exactly-once rule over a prefix can pair two items that have a twin among
    // the dropped ones: the edge would be false, and the dropped items were
    // never counted, so nothing can tell which pairs are. So no `moved_from`
    // edge is emitted at all, and `graph.incomplete` says `move_items` (R71,
    // R73). A reader sees why the list is empty.
    if !work.items_dropped {
        edges.extend(move_edges(&pair_items(&move_items), &hunks));
    }
    drop(move_items);
    // Docs of the rules commit's tree govern hunks (R72, I4).
    let paths: Vec<FilePaths> = changes
        .iter()
        .map(|c| (c.old_path.as_deref(), c.new_path.as_deref()))
        .collect();
    let globs_ok: Vec<bool> = classified.files.iter().map(|c| c.globs_ok).collect();
    let found = governs(
        &repo,
        rules_id,
        &sources.rules,
        &paths,
        &files,
        &hunks,
        &globs_ok,
    )?;
    edges.extend(found.edges);
    // The clauses of the changed governance Markdown files (M3.1), whose sides
    // were charged to the parse budget in the file loop.
    let clauses = clause_graph(&md_files, &paths, &hunks, &mut model_work());
    for &(file, reason) in &clauses.reasons {
        let path = paths
            .get(file)
            .and_then(|(old, new)| new.or(*old))
            .unwrap_or_default();
        not_analyzed.push((path.to_vec(), reason, file));
    }
    edges.extend(clauses.edges);
    // The changed symbols and the hunks that define them (R77).
    let mut symbols = defines_edges(&relations.changed, &hunks, &files, &paths);
    // The uses of those symbols, inside the changed files (R78).
    let mut scan = super::uses::ScanInput {
        repo: &repo,
        head: head_id,
        opts,
        scope: super::unchanged::ScanScope::of(&changes, &same_content),
        meters: super::unchanged::Meters {
            parsers: &mut work.parsers,
            parse_used: &mut work.parse_used,
            parse_spent: &mut work.parse_spent,
            idents_used: &mut work.idents_used,
        },
    };
    super::uses::add_uses(&mut symbols, &relations.changed, &paths, &mut scan);
    edges.extend(symbols.edges);
    // The tests that may cover each source file (R82 to R84), at the head.
    let covered = cover(&CoverIn {
        repo: &repo,
        head: head_id,
        paths: &paths,
        files: &files,
        hunks: &hunks,
        has_reason: &has_reason,
        tests: &test_infos,
        opts,
        reads: symbols.reads,
    });
    edges.extend(covered.edges);
    for (file, test_links) in files.iter_mut().zip(covered.test_links) {
        file.test_links = test_links;
    }
    let mut nodes = found.nodes;
    nodes.extend(symbols.nodes);
    nodes.extend(covered.nodes);
    nodes.extend(clauses.nodes);
    // By raw path bytes, then reason, without repeats. A path belongs to one
    // file, so the index never changes the order.
    not_analyzed.sort();
    not_analyzed.dedup();
    let not_analyzed = not_analyzed
        .into_iter()
        .map(|(path, reason, file)| NotAnalyzed {
            file,
            path: escape_text(&path),
            path_bytes_hex: hex(&path),
            reason,
        })
        .collect();
    let (nodes, edges) = super::graph::finish(nodes, edges);
    let cohorts = {
        let ids: Vec<&str> = hunks.iter().map(|h| h.id.as_str()).collect();
        super::cohorts::cohorts_of(&ids, &nodes, &edges)
    };
    // Each code once, sorted (R68). A bound that cut the graph adds its code.
    let mut incomplete: Vec<String> = found.incomplete.iter().map(|c| (*c).to_owned()).collect();
    incomplete.extend(symbols.incomplete.iter().map(|c| (*c).to_owned()));
    incomplete.extend(covered.incomplete.iter().map(|c| (*c).to_owned()));
    incomplete.extend(clauses.incomplete.iter().map(|c| (*c).to_owned()));
    if work.symbols_walk {
        incomplete.push("symbols_walk".to_owned());
    }
    if work.items_dropped {
        incomplete.push("move_items".to_owned());
    }
    incomplete.sort();
    incomplete.dedup();
    let model = Model {
        schema_version: SCHEMA_VERSION,
        analyzer_version: analyzer_version(opts),
        revisions: Revisions {
            base: base_id.to_string(),
            head: head_id.to_string(),
            merge_base: merge_base.to_string(),
        },
        rules: Rules {
            explicit: rules.is_some(),
            oids: sources.oids.iter().map(|o| o.to_string()).collect(),
        },
        config,
        files,
        hunks,
        cohorts,
        nodes,
        edges,
        graph: super::graph::Graph { incomplete },
        not_analyzed,
    };
    Ok((model, relations))
}

#[cfg(test)]
mod tests {
    use super::{BLOB_READS, DIFF_CALLS, build_model_with_lock_cap};
    use crate::model::flags::{LOCK_PARSES, LOCK_READS};
    use crate::{Flag, Model, Options, build_model};
    use review_testkit::{
        RepoBuilder, eq_classes, exact_lock_renames, exact_renames_into_lock_names,
        lock_binary_blob, lock_comment_blob, lock_pointer_blob, mode_only,
    };

    fn counts() -> (usize, usize) {
        (DIFF_CALLS.with(|c| c.get()), BLOB_READS.with(|c| c.get()))
    }

    fn reset() {
        DIFF_CALLS.with(|c| c.set(0));
        BLOB_READS.with(|c| c.set(0));
    }

    fn text(tag: &str, n: usize, edit: bool) -> Vec<u8> {
        (0..n)
            .map(|i| {
                if edit && i == n / 2 {
                    format!("{tag} EDITED {i}\n")
                } else {
                    format!("{tag} line {i}\n")
                }
            })
            .collect::<String>()
            .into_bytes()
    }

    /// Paths `a`, `b`, `c`, ... each hold the same old and new text.
    fn same_pair_at(paths: &[&str]) -> (RepoBuilder, String, String) {
        let mut repo = RepoBuilder::new();
        for p in paths {
            repo.write(p, &text("same", 40, false));
        }
        let base = repo.commit("base");
        for p in paths {
            repo.write(p, &text("same", 40, true));
        }
        let head = repo.commit("head");
        (repo, base, head)
    }

    #[test]
    fn a_pair_seen_again_is_diffed_once_and_has_the_same_hunks() {
        let (repo, base, head) = same_pair_at(&["a.txt", "b.txt", "c.txt"]);
        reset();
        let m = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
        // One diff for three paths: the work does not grow with the paths.
        assert_eq!(counts().0, 1, "diff calls");
        let of = |file: usize| -> Vec<(usize, usize, usize, usize)> {
            m.hunks
                .iter()
                .filter(|h| h.file == file)
                .map(|h| (h.old_start, h.old_len, h.new_start, h.new_len))
                .collect()
        };
        assert!(!of(0).is_empty());
        assert_eq!(of(0), of(1));
        assert_eq!(of(0), of(2));
    }

    #[test]
    fn two_different_pairs_are_two_diffs() {
        // The cache key is the pair of oids: the old side alone would reuse the
        // wrong hunks.
        let mut repo = RepoBuilder::new();
        repo.write("a.txt", &text("same", 40, false));
        repo.write("b.txt", &text("same", 40, false));
        let base = repo.commit("base");
        repo.write("a.txt", &text("same", 40, true));
        let mut other = text("same", 40, false);
        other.extend_from_slice(b"appended\n");
        repo.write("b.txt", &other);
        let head = repo.commit("head");
        reset();
        let m = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
        assert_eq!(counts().0, 2);
        assert_ne!(m.hunks[0].old_start, m.hunks[1].old_start);
    }

    #[test]
    fn equal_oids_are_read_once_and_not_diffed() {
        // R33: a mode-only change is one blob on both sides. It is read once
        // (to classify it: binary, pointer, non-UTF-8) and never diffed. This
        // test said "read zero times" before R33; that was the defect.
        let s = mode_only();
        reset();
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        assert_eq!(counts(), (0, 1));
        assert_eq!(m.hunks.len(), 1);
        assert_eq!(m.hunks[0].old_len + m.hunks[0].new_len, 0);
    }

    #[test]
    fn equal_oids_are_not_charged_to_the_diff_budget() {
        // No diff runs for a pair of equal blobs, so a budget of 1 byte does
        // not degrade it: the size cap applies, the diff budget does not.
        let s = eq_classes();
        let opts = Options {
            max_total_diff_bytes: 1,
            ..Options::default()
        };
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        assert!(
            m.not_analyzed
                .iter()
                .all(|n| n.reason != super::Reason::DiffBudgetExceeded),
            "{:#?}",
            m.not_analyzed
        );
    }

    #[test]
    fn the_budget_counts_each_pair_once() {
        // One pair is about 2 * 40 lines * 12 bytes. A budget of 1.5 pairs
        // covers three paths with the same pair (one charge). A fourth path
        // with another pair needs a second charge and degrades.
        let mut repo = RepoBuilder::new();
        for p in ["a.txt", "b.txt", "c.txt"] {
            repo.write(p, &text("same", 40, false));
        }
        repo.write("d.txt", &text("other", 40, false));
        let base = repo.commit("base");
        for p in ["a.txt", "b.txt", "c.txt"] {
            repo.write(p, &text("same", 40, true));
        }
        repo.write("d.txt", &text("other", 40, true));
        let head = repo.commit("head");
        let pair = (text("same", 40, false).len() + text("same", 40, true).len()) as u64;
        let opts = Options {
            max_total_diff_bytes: pair + pair / 2,
            ..Options::default()
        };
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let listed: Vec<_> = m
            .not_analyzed
            .iter()
            .map(|n| (n.path.as_str(), n.reason))
            .collect();
        assert_eq!(listed, [("d.txt", super::Reason::DiffBudgetExceeded)]);
        // a, b, c have line hunks; d has its one zero-line hunk.
        assert_eq!(m.files.len(), 4);
        assert!(m.hunks.iter().filter(|h| h.file < 3).all(|h| h.new_len > 0));
        let d: Vec<_> = m.hunks.iter().filter(|h| h.file == 3).collect();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].new_len + d[0].old_len, 0);
    }

    // ---- F3: the parse of an exact-rename baseline is bounded ----

    fn parses() -> usize {
        LOCK_PARSES.with(|c| c.get())
    }

    fn flagged(m: &Model, dir: &str) -> bool {
        let path = format!("{dir}/Cargo.lock");
        let file = m
            .files
            .iter()
            .position(|f| f.new_path.as_deref() == Some(path.as_str()))
            .unwrap_or_else(|| panic!("no file {path}"));
        assert_eq!(m.files[file].status, "renamed", "{path}");
        let mut flags = m.hunks.iter().filter(|h| h.file == file).map(|h| &h.flags);
        let first = flags.next().expect("a hunk");
        assert!(flags.all(|f| f == first), "one answer for the file");
        first.contains(&Flag::LockfileNewSource)
    }

    fn with_cap(blobs: &[(&str, &str, usize)], cap: u64) -> (Model, usize) {
        let s = exact_lock_renames(blobs);
        LOCK_PARSES.with(|c| c.set(0));
        let m = build_model_with_lock_cap(
            s.repo.path(),
            &s.base,
            &s.head,
            None,
            &Options::default(),
            cap,
        )
        .unwrap();
        (m, parses())
    }

    /// Three distinct blobs of 100 bytes against a cap of 250: the first two are
    /// parsed (200 bytes, no source, no flag) and the third would pass the cap,
    /// so it is not parsed and flags (the tool cannot prove it holds no source).
    #[test]
    fn a_blob_that_would_pass_the_parse_cap_is_flagged_and_not_parsed() {
        let blobs = [("a", "one", 100), ("b", "two", 100), ("c", "three", 100)];
        let (m, parsed) = with_cap(&blobs, 250);
        assert_eq!(parsed, 2, "parses");
        assert!(!flagged(&m, "a"));
        assert!(!flagged(&m, "b"));
        assert!(flagged(&m, "c"));
    }

    /// A blob that two paths hold is charged once: 100 + 100 = 200 fits in 250,
    /// and the later path of the repeated blob gets the cached answer. Charging
    /// the cache hit would make 300 and flag `c`.
    #[test]
    fn a_repeated_blob_is_charged_once() {
        let blobs = [("a", "same", 100), ("b", "same", 100), ("c", "other", 100)];
        let (m, parsed) = with_cap(&blobs, 250);
        assert_eq!(parsed, 2, "parses");
        assert!(!flagged(&m, "a"));
        assert!(!flagged(&m, "b"));
        assert!(!flagged(&m, "c"));
    }

    /// A blob that fits exactly is parsed, and one byte less does not fit.
    #[test]
    fn a_blob_that_fits_the_parse_cap_exactly_is_parsed() {
        let blobs = [("a", "one", 100), ("b", "two", 100)];
        let (m, parsed) = with_cap(&blobs, 200);
        assert_eq!(parsed, 2, "parses at the cap");
        assert!(!flagged(&m, "a") && !flagged(&m, "b"));
        let (m, parsed) = with_cap(&blobs, 199);
        assert_eq!(parsed, 1, "parses one byte under");
        assert!(!flagged(&m, "a") && flagged(&m, "b"));
    }

    fn with_cap_bytes(blobs: &[(&str, Vec<u8>)], cap: u64) -> (Model, usize, usize) {
        let s = exact_renames_into_lock_names(blobs);
        LOCK_PARSES.with(|c| c.set(0));
        LOCK_READS.with(|c| c.set(0));
        let m = build_model_with_lock_cap(
            s.repo.path(),
            &s.base,
            &s.head,
            None,
            &Options::default(),
            cap,
        )
        .unwrap();
        (m, LOCK_READS.with(|c| c.get()), parses())
    }

    /// Reading and scanning a blob is work, so a binary blob and an LFS pointer
    /// are charged to the budget like a blob that parses, and not parsed. A
    /// binary blob of 100 bytes against a cap of 150 leaves 50: the text blob
    /// after it would pass the cap, so it is not read and flags. (Charged only on
    /// a parse, the text blob would parse, hold no source and not flag.)
    #[test]
    fn a_binary_blob_is_charged_and_leaves_less_for_the_next() {
        let blobs = [
            ("a", lock_binary_blob("bin", 100)),
            ("b", lock_comment_blob("txt", 100)),
        ];
        let (m, reads, parsed) = with_cap_bytes(&blobs, 150);
        assert!(flagged(&m, "a"), "binary is unprovable");
        assert!(flagged(&m, "b"), "past the cap, not read");
        assert_eq!((reads, parsed), (1, 0), "reads, parses");
    }

    /// The same for a pointer, and a third blob over the cap is not read (the
    /// read counter) and flags. Nothing is parsed up to there. With a cap that
    /// fits all three, the third is read and parsed and does not flag.
    #[test]
    fn a_pointer_and_a_binary_blob_are_charged_and_a_third_over_the_cap_is_not_read() {
        let pointer = lock_pointer_blob("ptr");
        let blobs = [
            ("a", lock_binary_blob("bin", 100)),
            ("b", pointer.clone()),
            ("c", lock_comment_blob("txt", 100)),
        ];
        let fits_two = 100 + pointer.len() as u64;
        let (m, reads, parsed) = with_cap_bytes(&blobs, fits_two + 99);
        assert!(flagged(&m, "a") && flagged(&m, "b") && flagged(&m, "c"));
        assert_eq!((reads, parsed), (2, 0), "the third is not read");
        let (m, reads, parsed) = with_cap_bytes(&blobs, fits_two + 100);
        assert!(flagged(&m, "a") && flagged(&m, "b"));
        assert!(!flagged(&m, "c"), "it fits and holds no source");
        assert_eq!((reads, parsed), (3, 1), "all read, one parsed");
    }

    #[test]
    fn the_real_cap_is_sixteen_mebibytes() {
        assert_eq!(super::MAX_LOCK_BASELINE_BYTES, 16 * 1024 * 1024);
    }

    // ---- M1.3: which sides are parsed, and what a parse is charged (R56, R57) ----

    use crate::model::Reason;
    use crate::parse::{CALLBACKS_TOTAL, PARSED_BYTES, PARSES, SERVED_TOTAL};

    fn reset_parses() {
        for c in [&PARSED_BYTES, &SERVED_TOTAL, &CALLBACKS_TOTAL] {
            c.with(|c| c.set(0));
        }
        PARSES.with(|c| c.set(0));
    }

    fn sides_parsed() -> usize {
        PARSES.with(|c| c.get())
    }

    fn reasons_of(m: &Model, path: &str) -> Vec<Reason> {
        let file = m
            .files
            .iter()
            .position(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
            .unwrap_or_else(|| panic!("no file {path}"));
        m.not_analyzed
            .iter()
            .filter(|n| n.file == file)
            .map(|n| n.reason)
            .collect()
    }

    fn py_text(n: usize, edit: bool) -> Vec<u8> {
        (0..n)
            .map(|i| {
                let k = if edit && i == n / 2 { 1000 + i } else { i };
                format!("def f{i}(x):\n    return x + {k}\n\n")
            })
            .collect::<String>()
            .into_bytes()
    }

    /// An added file parses its new side only, a deleted file its old side only,
    /// a modified file both (R57).
    #[test]
    fn added_and_deleted_files_parse_one_side() {
        let mut repo = RepoBuilder::new();
        repo.write("gone.py", &py_text(10, false));
        repo.write("mod.py", &py_text(10, false));
        let base = repo.commit("base");
        repo.remove("gone.py");
        // Not the same text as `gone.py`: that would be an exact rename.
        repo.write("new.py", b"x = 1\ny = 2\n");
        repo.write("mod.py", &py_text(10, true));
        let head = repo.commit("head");
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
        assert_eq!(sides_parsed(), 1 + 1 + 2, "gone, new, mod (two sides)");
        assert!(m.not_analyzed.is_empty(), "{:?}", m.not_analyzed);
    }

    /// R57: no parse, and no parse reason, for a generated file, a lockfile, a
    /// binary file, a file that is not UTF-8, a blob over the cap, a symlink and
    /// an LFS pointer. The generated file and the pointer would not parse, so a
    /// parse would show.
    #[test]
    fn files_that_are_not_parsed() {
        let broken: &[u8] = b"def a(:\n    pass\n";
        let mut repo = RepoBuilder::new();
        repo.write(
            ".review-tool/config.toml",
            b"version = 1\ngenerated = ['gen/**']\n",
        );
        let big = |tag: &str| format!("# {tag}\n{}", "x = 1\n".repeat(600)).into_bytes();
        repo.write("gen/g.py", &py_text(5, false));
        repo.write("Cargo.lock", b"# one\n");
        repo.write("bin.py", b"x = 1\n\0\n");
        repo.write("latin.py", b"x = '\xe9'\n");
        repo.write("big.py", &big("old"));
        repo.symlink("link.py", "target_a");
        let pointer = |digit: char| {
            format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 5\n",
                digit.to_string().repeat(64)
            )
            .into_bytes()
        };
        repo.write("ptr.py", &pointer('a'));
        let base = repo.commit("base");
        repo.write("gen/g.py", broken);
        repo.write("Cargo.lock", b"# two\n");
        repo.write("bin.py", b"x = 2\n\0\n");
        repo.write("latin.py", b"x = '\xe8'\n");
        repo.write("big.py", &big("new"));
        repo.remove("link.py");
        repo.symlink("link.py", "target_b");
        repo.write("ptr.py", &pointer('b'));
        let head = repo.commit("head");
        let opts = Options {
            max_blob_bytes: 2000,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(sides_parsed(), 0, "nothing was parsed");
        for (path, want) in [
            ("gen/g.py", vec![]),
            ("Cargo.lock", vec![]),
            ("bin.py", vec![Reason::Binary]),
            ("latin.py", vec![Reason::NonUtf8]),
            ("big.py", vec![Reason::TooLarge]),
            ("link.py", vec![Reason::Symlink]),
            ("ptr.py", vec![Reason::LfsPointer]),
        ] {
            assert_eq!(reasons_of(&m, path), want, "{path}");
        }
    }

    const BOTH: &[u8] = b"#![allow(dead_code)]\n";
    const BOTH_EDITED: &[u8] = b"#![allow(dead_code)]\n#![allow(unused)]\n";

    /// Text that parses as Python (a comment) and as Rust (an inner attribute),
    /// at four paths: three Python names, and one Rust name.
    fn same_pair_two_languages() -> (RepoBuilder, String, String) {
        let names = ["x1.py", "x2.py", "x3.pyi", "y.rs"];
        let mut repo = RepoBuilder::new();
        for n in names {
            repo.write(n, BOTH);
        }
        let base = repo.commit("base");
        for n in names {
            repo.write(n, BOTH_EDITED);
        }
        let head = repo.commit("head");
        (repo, base, head)
    }

    /// R56: a pair is charged once per language. Three Python names for one pair
    /// are parsed and charged once, and the Rust name of the same pair is a
    /// second charge. A side is charged the larger of its length and its served
    /// bytes, so the Python charge is worked out from the parse, not from the
    /// lengths alone.
    #[test]
    fn a_pair_seen_again_is_parsed_and_charged_once() {
        let (repo, base, head) = same_pair_two_languages();
        let charge = |lang| -> u64 {
            [BOTH, BOTH_EDITED]
                .into_iter()
                .map(|s| {
                    let served = crate::parse::Parsers::new().check_counted(lang, s).1.served;
                    served.max(s.len() as u64)
                })
                .sum()
        };
        let python = charge(crate::model::language::Language::Python);
        let rust = charge(crate::model::language::Language::Rust);
        // Room for the Python charge and the Rust charge.
        let opts = Options {
            max_total_parse_bytes: python + rust,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(sides_parsed(), 4, "Python twice, Rust twice, never a third");
        assert!(m.not_analyzed.is_empty(), "{:?}", m.not_analyzed);
        // One byte short of the Rust old side: the Rust pair is refused before
        // it is parsed. Charging the Python name three times would have starved
        // `x2.py` too.
        let opts = Options {
            max_total_parse_bytes: python + BOTH.len() as u64 - 1,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(sides_parsed(), 2, "the Rust pair is refused before parsing");
        assert_eq!(reasons_of(&m, "x1.py"), []);
        assert_eq!(reasons_of(&m, "x2.py"), []);
        assert_eq!(reasons_of(&m, "x3.pyi"), []);
        assert_eq!(reasons_of(&m, "y.rs"), [Reason::ParseBudgetExceeded]);
    }

    /// Review Focus 5: a repository of hostile files. The bytes parsed stay under
    /// `max_total_parse_bytes`, later files degrade, and the work done is within
    /// the bound of R54 for every side that was parsed.
    #[test]
    fn a_repo_of_hostile_files_stays_within_the_parse_budget() {
        // The old side is valid, so the new (hostile) side is parsed too.
        let valid = |i: usize, name: &str| {
            if name.ends_with(".rs") {
                format!("fn v{i}() {{}}\n")
            } else {
                format!("v{i} = 0\n")
            }
        };
        let hostile = |i: usize, name: &str, unit: &str| {
            let mut v = valid(i, name).into_bytes();
            v.extend(unit.repeat(16 * 1024).bytes());
            v
        };
        let mut repo = RepoBuilder::new();
        let mut paths = Vec::new();
        for i in 0..12 {
            let (name, unit) = match i % 3 {
                0 => (format!("h{i:02}.py"), "~in "),
                1 => (format!("h{i:02}.py"), "\t=~"),
                _ => (format!("h{i:02}.rs"), "r#\""),
            };
            repo.write(&name, valid(i, &name).as_bytes());
            paths.push((name, unit));
        }
        let base = repo.commit("base");
        let mut sides = 0u64;
        for (i, (name, unit)) in paths.iter().enumerate() {
            let bytes = hostile(i, name, unit);
            sides += (valid(i, name).len() + bytes.len()) as u64;
            repo.write(name, &bytes);
        }
        let head = repo.commit("head");
        // Room for about a third of the files.
        let budget = sides / 3;
        let opts = Options {
            max_total_parse_bytes: budget,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let parsed = PARSED_BYTES.with(|c| c.get());
        assert!(parsed <= budget, "parsed {parsed} of {budget}");
        assert!(parsed > 0, "some files were parsed");
        let budgeted = m
            .not_analyzed
            .iter()
            .filter(|n| n.reason == Reason::ParseBudgetExceeded)
            .count();
        assert!(budgeted > 0, "later files degrade");
        // Some files were not parsed at all.
        assert!(sides_parsed() < 2 * 12);
        // The work is bounded by R54 for what was parsed: at most the cap of
        // `8 * len + 4 MiB` plus one chunk for each side parsed.
        let cap = 8 * parsed + (4 * 1024 * 1024 + 4096) * sides_parsed() as u64;
        assert!(SERVED_TOTAL.with(|c| c.get()) <= cap);
        assert!(CALLBACKS_TOTAL.with(|c| c.get()) <= parsed / 8 + 1025 * sides_parsed() as u64);
        // Every file is listed, with its line hunks.
        assert_eq!(m.files.len(), 12);
        assert!(m.hunks.iter().all(|h| h.old_len + h.new_len > 0));
    }

    // ---- R56 amended: a side is charged the larger of its length and its served bytes ----

    /// The bytes tree-sitter serves for the old and the new side of a file: what
    /// the engine's own parse of it counts.
    fn served_for(lang: crate::model::language::Language, sides: [&[u8]; 2]) -> u64 {
        let mut parsers = crate::parse::Parsers::new();
        sides
            .into_iter()
            .map(|s| parsers.check_counted(lang, s).1.served)
            .sum()
    }

    /// The first text of R56 charged the input length only. A 4 KiB Rust file of
    /// `r#"` makes the lexer serve about 20 times its length (85 KB measured), so
    /// many small hostile files fit under a budget of input bytes and cost far
    /// more. With the larger of length and served bytes as the charge, the total
    /// served is at most the budget plus what the one file that passes it served:
    /// before that file, the total charged was within the budget, and each side
    /// is charged at least what it served. Later files are not parsed.
    #[test]
    fn many_small_hostile_files_are_bounded_by_the_bytes_served() {
        use crate::model::language::Language::Rust;
        let valid = |i: usize| format!("fn v{i}() {{}}\n");
        let hostile = |i: usize| format!("{}{}", valid(i), "r#\"".repeat(1300));
        let mut repo = RepoBuilder::new();
        for i in 0..24 {
            repo.write(format!("h{i:02}.rs"), valid(i).as_bytes());
        }
        let base = repo.commit("base");
        let mut input = 0u64;
        let mut one_file = 0u64;
        for i in 0..24 {
            repo.write(format!("h{i:02}.rs"), hostile(i).as_bytes());
            input += (valid(i).len() + hostile(i).len()) as u64;
            one_file = one_file.max(served_for(
                Rust,
                [valid(i).as_bytes(), hostile(i).as_bytes()],
            ));
        }
        let head = repo.commit("head");
        // Room for the input four times over: the length alone never trips it.
        let budget = 4 * input;
        assert!(
            one_file > 10 * 3900,
            "the fixture is dear: {one_file} served"
        );
        let opts = Options {
            max_total_parse_bytes: budget,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let served = SERVED_TOTAL.with(|c| c.get());
        assert!(
            served <= budget + one_file,
            "served {served}, budget {budget}, one file {one_file}"
        );
        let degraded = m
            .not_analyzed
            .iter()
            .filter(|n| n.reason == Reason::ParseBudgetExceeded)
            .count();
        assert!(degraded >= 12, "later files degrade: {degraded} of 24");
        // The first files are real verdicts, and the rest keep their hunks.
        let errors = m
            .not_analyzed
            .iter()
            .filter(|n| n.reason == Reason::ParseError)
            .count();
        assert!(
            errors >= 1 && errors + degraded == 24,
            "{errors} {degraded}"
        );
        assert_eq!(m.files.len(), 24);
        assert!(m.hunks.iter().all(|h| h.old_len + h.new_len > 0));
    }

    /// The charge of a side is the larger of its length and the bytes served, and
    /// a file that passes the budget while it is parsed keeps its verdict: the
    /// next file is the first to degrade. Two valid pairs with a budget of exactly
    /// their two lengths: the lexer serves a few bytes more than the length, so
    /// the first file tips the budget and the second does not fit.
    #[test]
    fn a_side_is_charged_the_larger_of_its_length_and_its_served_bytes() {
        use crate::model::language::Language::Python;
        let pair = |n: usize| [py_text(n, false), py_text(n, true)];
        let (a, b) = (pair(30), pair(31));
        let lens = |p: &[Vec<u8>; 2]| (p[0].len() + p[1].len()) as u64;
        assert!(
            served_for(Python, [&a[0], &a[1]]) > lens(&a),
            "served is larger"
        );
        let mut repo = RepoBuilder::new();
        repo.write("a.py", &a[0]);
        repo.write("b.py", &b[0]);
        let base = repo.commit("base");
        repo.write("a.py", &a[1]);
        repo.write("b.py", &b[1]);
        let head = repo.commit("head");
        let opts = Options {
            max_total_parse_bytes: lens(&a) + lens(&b),
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(reasons_of(&m, "a.py"), [], "it keeps its verdict");
        assert_eq!(reasons_of(&m, "b.py"), [Reason::ParseBudgetExceeded]);
        // a.py has both sides parsed. b.py has its old side parsed, which fits,
        // and its new side refused (R56, checked before each side).
        assert_eq!(sides_parsed(), 3, "a.py twice, b.py's old side once");
    }

    /// The capacity of the default budget for honest source: valid Python and
    /// Rust files serve at most twice their length (1.0 for a small file, about
    /// 1.9 at 70 KB), so 8 MiB of budget holds about 4 MiB of source or more.
    #[test]
    fn honest_files_serve_at_most_twice_their_length() {
        let rs = |n: usize, edit: bool| -> Vec<u8> {
            (0..n)
                .map(|i| {
                    let k = if edit && i == n / 2 { 1000 + i } else { i };
                    format!("fn f{i}(x: u32) -> u32 {{\n    x + {k}\n}}\n\n")
                })
                .collect::<String>()
                .into_bytes()
        };
        let mut repo = RepoBuilder::new();
        let sizes = [5, 30, 300, 2000];
        for n in sizes {
            repo.write(format!("m{n}.py"), &py_text(n, false));
            repo.write(format!("m{n}.rs"), &rs(n, false));
        }
        let base = repo.commit("base");
        for n in sizes {
            repo.write(format!("m{n}.py"), &py_text(n, true));
            repo.write(format!("m{n}.rs"), &rs(n, true));
        }
        let head = repo.commit("head");
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
        assert!(m.not_analyzed.is_empty(), "{:?}", m.not_analyzed);
        let (len, served) = (
            PARSED_BYTES.with(|c| c.get()),
            SERVED_TOTAL.with(|c| c.get()),
        );
        assert!(
            len > 0 && served <= 2 * len,
            "served {served} for {len} bytes"
        );
    }

    // ---- F4: a side over 1 MiB is never parsed ----

    /// With the blob cap raised, a side of 1 MiB is parsed and one of 1 MiB and
    /// a byte is `parse_budget_exceeded` with no parse and no charge: the next
    /// file still has the whole budget.
    #[test]
    fn a_side_over_one_mebibyte_is_a_budget_reason_and_costs_no_charge() {
        let mib = 1024 * 1024;
        let line = "x  = 1 \n";
        let exact = line.repeat(mib / 8).into_bytes();
        let over = format!("{}\n", line.repeat(mib / 8)).into_bytes();
        let mut repo = RepoBuilder::new();
        repo.write("a_exact.py", b"x = 0\n");
        repo.write("b_over_new.py", b"x = 0\n");
        repo.write("c_over_old.py", &over);
        repo.write("d_after.py", b"x = 0\n");
        let base = repo.commit("base");
        repo.write("a_exact.py", &exact);
        repo.write("b_over_new.py", &over);
        repo.write("c_over_old.py", b"x = 1\n");
        repo.write("d_after.py", b"x = 1\n");
        let head = repo.commit("head");
        let opts = Options {
            max_blob_bytes: 2 * mib as u64,
            // Room for the exact file and the small ones, and not for an
            // oversize side: if it were charged, `d_after.py` would be refused.
            max_total_parse_bytes: 3 * mib as u64,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(reasons_of(&m, "a_exact.py"), []);
        assert_eq!(
            reasons_of(&m, "b_over_new.py"),
            [Reason::ParseBudgetExceeded]
        );
        assert_eq!(
            reasons_of(&m, "c_over_old.py"),
            [Reason::ParseBudgetExceeded]
        );
        assert_eq!(reasons_of(&m, "d_after.py"), []);
        // a: both sides. b: its old side (the new is over). c: none (the old is
        // over, and the old side comes first). d: both sides.
        assert_eq!(sides_parsed(), 2 + 1 + 2);
        assert!(m.hunks.iter().all(|h| h.old_len + h.new_len > 0));
    }

    // ---- F3: the budget is checked before each side ----

    /// A side 1 that is clean and tips the budget makes the file
    /// `parse_budget_exceeded`, and side 2 is not parsed. The budget is exactly
    /// the two lengths: the old side serves a few bytes more than its length, so
    /// the new side no longer fits.
    #[test]
    fn a_clean_side_that_tips_the_budget_leaves_the_new_side_unparsed() {
        let (old, new) = (py_text(30, false), py_text(30, true));
        let mut repo = RepoBuilder::new();
        repo.write("a.py", &old);
        let base = repo.commit("base");
        repo.write("a.py", &new);
        let head = repo.commit("head");
        let opts = Options {
            max_total_parse_bytes: (old.len() + new.len()) as u64,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(reasons_of(&m, "a.py"), [Reason::ParseBudgetExceeded]);
        assert_eq!(sides_parsed(), 1, "the old side only");
        assert!(m.hunks.iter().all(|h| h.old_len + h.new_len > 0));
        // With a little more room the same file is clean.
        let opts = Options {
            max_total_parse_bytes: (old.len() + new.len() + 64) as u64,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(reasons_of(&m, "a.py"), []);
        assert_eq!(sides_parsed(), 2);
    }

    /// One file overshoots the budget by at most one side's cap. A clean old
    /// side of 600 KB charges about 1 MB, which leaves no room for the 1 MiB
    /// hostile new side that would serve 12.6 MB: it is not parsed. With the
    /// whole-file check it was parsed, because the two lengths fit.
    #[test]
    fn a_file_cannot_overshoot_the_budget_by_two_sides() {
        let rs = |n: usize| -> Vec<u8> {
            (0..n)
                .map(|i| format!("fn f{i}(x: u32) -> u32 {{\n    x + {i}\n}}\n\n"))
                .collect::<String>()
                .into_bytes()
        };
        let old = rs(15_000);
        let new = "r#\"".repeat(1024 * 1024 / 3).into_bytes();
        assert!(old.len() < 700_000 && new.len() <= 1024 * 1024);
        let mut repo = RepoBuilder::new();
        repo.write("big.rs", &old);
        let base = repo.commit("base");
        repo.write("big.rs", &new);
        let head = repo.commit("head");
        let opts = Options {
            max_total_parse_bytes: (old.len() + new.len() + 1) as u64,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(reasons_of(&m, "big.rs"), [Reason::ParseBudgetExceeded]);
        assert_eq!(sides_parsed(), 1, "the hostile side was not parsed");
        // The bytes served are the old side's, at most twice its length.
        let served = SERVED_TOTAL.with(|c| c.get());
        assert!(served <= 2 * old.len() as u64, "served {served}");
    }

    /// Two hostile 1 MiB sides with a budget of 2 MiB: the old side stops at the
    /// served-bytes cap (`8 * len + 4 MiB`, 12 MiB) and ends the file. The total
    /// served is at most the budget, one side's cap and the lengths. A check of
    /// R54's cap in the engine, not of F3: the old side is not clean, so R55 ends
    /// the file before the new side under the whole-file check too (the F3 tests
    /// above are the ones that fail on it).
    #[test]
    fn hostile_mebibyte_sides_serve_at_most_one_sides_cap_over_the_budget() {
        let hostile = |tag: &str| format!("{tag}{}", "r#\"".repeat(349_000)).into_bytes();
        let (old, new) = (hostile("// a\n"), hostile("// b\n"));
        let mut repo = RepoBuilder::new();
        repo.write("h.rs", &old);
        let base = repo.commit("base");
        repo.write("h.rs", &new);
        let head = repo.commit("head");
        let budget = 2 * 1024 * 1024;
        let opts = Options {
            max_total_parse_bytes: budget,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(reasons_of(&m, "h.rs"), [Reason::ParseBudgetExceeded]);
        let side_cap = 8 * old.len() as u64 + 4 * 1024 * 1024 + 4096;
        let lengths = (old.len() + new.len()) as u64;
        let served = SERVED_TOTAL.with(|c| c.get());
        assert!(served <= budget + side_cap + lengths, "served {served}");
    }

    /// R56: once a side does not fit, the budget is spent for every later file,
    /// even a smaller one that would fit on its own. Budget 100: `a.py` charges
    /// about 50, `b.py` has a 60-byte side and is refused, and `c.py` has a
    /// 10-byte side that fits in what is left but must still be refused (file
    /// order, so the model does not depend on which file is small).
    #[test]
    fn a_refusal_stays_for_every_later_file_even_a_smaller_one() {
        let comment = |n: usize| format!("#{}\n", "x".repeat(n - 2)).into_bytes();
        let mut repo = RepoBuilder::new();
        repo.write("keep.txt", b"base\n");
        let base = repo.commit("base");
        repo.write("a.py", &comment(50));
        repo.write("b.py", &comment(60));
        repo.write("c.py", &comment(10));
        let head = repo.commit("head");
        let opts = Options {
            max_total_parse_bytes: 100,
            ..Options::default()
        };
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(reasons_of(&m, "a.py"), []);
        assert_eq!(reasons_of(&m, "b.py"), [Reason::ParseBudgetExceeded]);
        assert_eq!(reasons_of(&m, "c.py"), [Reason::ParseBudgetExceeded]);
        assert_eq!(sides_parsed(), 1, "only a.py was parsed");
    }

    /// R55: the old side is parsed first, and a side that is not clean ends the
    /// file. An old side with a syntax error and a new side that parses: only the
    /// old side is parsed. (The reverse, a clean old side and a broken new side,
    /// parses both.)
    #[test]
    fn the_old_side_is_parsed_first_and_a_bad_one_ends_the_file() {
        let mut repo = RepoBuilder::new();
        repo.write("old_bad.py", b"def a(:\n    pass\n");
        repo.write("new_bad.py", b"def a():\n    pass\n");
        let base = repo.commit("base");
        repo.write("old_bad.py", b"def a():\n    pass\n");
        repo.write("new_bad.py", b"def a(:\n    pass\n");
        let head = repo.commit("head");
        let opts = Options::default();

        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(reasons_of(&m, "old_bad.py"), [Reason::ParseError]);
        assert_eq!(reasons_of(&m, "new_bad.py"), [Reason::ParseError]);
        // old_bad.py: its old side only. new_bad.py: both.
        assert_eq!(sides_parsed(), 1 + 2);

        // Alone, the file with the bad old side parses exactly one side.
        let mut repo = RepoBuilder::new();
        repo.write("a.py", b"def a(:\n    pass\n");
        let base = repo.commit("base");
        repo.write("a.py", b"def a():\n    pass\n");
        let head = repo.commit("head");
        reset_parses();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(reasons_of(&m, "a.py"), [Reason::ParseError]);
        assert_eq!(sides_parsed(), 1, "the new side was not parsed");
    }

    // ---- M1.4: labels come from the same parse (R62) ----

    use super::{EXTRACTS, WALK_CAP, build_model_inner};
    use crate::model::ChangeKind;
    use crate::model::changed::{SymState, Via};
    use crate::model::flags::MAX_LOCK_BASELINE_BYTES;
    use crate::model::language::Language;
    use crate::model::moves::Side;
    use std::rc::Rc;

    const COMPACT: &str = "fn total(items: &[u32]) -> u32 {\nlet mut sum = 0;\nfor item in items {\nsum += item;\n}\nsum\n}\n";
    const SPREAD: &str = "fn total(items: &[u32]) -> u32 {\n    let mut sum = 0;\n\n    for item in items {\n        sum += item;\n    }\n\n    sum\n}\n";

    /// Each path holds the same re-indented Rust function.
    fn reindent_at(paths: &[&str]) -> (RepoBuilder, String, String) {
        let mut repo = RepoBuilder::new();
        for p in paths {
            repo.write(p, COMPACT.as_bytes());
        }
        let base = repo.commit("base");
        for p in paths {
            repo.write(p, SPREAD.as_bytes());
        }
        let head = repo.commit("head");
        (repo, base, head)
    }

    fn reset_extracts() {
        EXTRACTS.with(|c| c.set(0));
    }

    /// Runs `f` with the walk cap forced to `cap`, and puts it back.
    fn with_walk_cap<T>(cap: Option<u64>, f: impl FnOnce() -> T) -> T {
        WALK_CAP.with(|c| c.set(cap));
        let out = f();
        WALK_CAP.with(|c| c.set(None));
        out
    }

    fn kinds_in(m: &Model) -> Vec<ChangeKind> {
        m.hunks.iter().map(|h| h.change_kind).collect()
    }

    /// A side whose walk passes the cap has no facts: no label, and it is not a
    /// parse reason, because the parse itself was clean (R62).
    #[test]
    fn a_file_over_the_walk_cap_has_no_labels_and_no_parse_reason() {
        let (repo, base, head) = reindent_at(&["a.rs"]);
        let opts = Options::default();
        let m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert_eq!(kinds_in(&m), [ChangeKind::WhitespaceOnly], "the control");
        let m = with_walk_cap(Some(0), || {
            build_model(repo.path(), &base, &head, None, &opts).unwrap()
        });
        assert_eq!(kinds_in(&m), [ChangeKind::Edit]);
        assert_eq!(reasons_of(&m, "a.rs"), []);
        assert!(m.not_analyzed.is_empty(), "{:?}", m.not_analyzed);
    }

    /// A pair seen under three paths is extracted once for each side.
    #[test]
    fn a_blob_pair_seen_again_is_extracted_once() {
        let (repo, base, head) = reindent_at(&["a.rs", "b.rs", "c.rs"]);
        reset_parses();
        reset_extracts();
        let m = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
        assert_eq!(sides_parsed(), 2, "one parse for each side");
        assert_eq!(EXTRACTS.with(|c| c.get()), 2, "one extract for each side");
        assert_eq!(kinds_in(&m), [ChangeKind::WhitespaceOnly; 3]);
    }

    // ---- M1.5b: symbols come from the same parse (R62, R75) ----

    use super::COLLECTED;

    fn collected_after<T>(f: impl FnOnce() -> T) -> (T, Vec<super::Collected>) {
        COLLECTED.with(|c| c.borrow_mut().clear());
        let out = f();
        (out, COLLECTED.with(|c| c.borrow().clone()))
    }

    /// A pair seen under three paths is collected once for each side, inside the
    /// parse of that side: no side is parsed a second time.
    #[test]
    fn symbols_are_collected_once_for_each_side_with_no_second_parse() {
        let (repo, base, head) = reindent_at(&["a.rs", "b.rs", "c.rs"]);
        reset_parses();
        let (_, seen) = collected_after(|| {
            build_model(repo.path(), &base, &head, None, &Options::default()).unwrap()
        });
        assert_eq!(sides_parsed(), 2, "one parse for each side");
        assert_eq!(seen.len(), 2, "one collect for each side: {seen:?}");
        for (room, found) in &seen {
            let (defs, idents, cut) = found.expect("symbols");
            assert_eq!((defs, cut), (1, false));
            assert!(idents > 0 && idents <= *room);
        }
    }

    /// The identifier records are one budget for the model: the second side gets
    /// what the first left, and the cap is `Options::max_index_records`.
    #[test]
    fn the_index_record_cap_is_shared_by_the_sides_of_a_model() {
        let (repo, base, head) = reindent_at(&["a.rs"]);
        let run = |cap: usize| {
            let opts = Options {
                max_index_records: cap,
                ..Options::default()
            };
            collected_after(|| build_model(repo.path(), &base, &head, None, &opts).unwrap()).1
        };
        let seen = run(Options::default().max_index_records);
        let (first, second) = (seen[0].1.expect("old"), seen[1].1.expect("new"));
        assert_eq!(seen[0].0, 2_000_000);
        assert_eq!(seen[1].0, 2_000_000 - first.1, "the room left");
        assert_eq!((first.2, second.2), (false, false));
        // A cap of 3 fills with the old side: the new side gets none.
        assert_eq!(run(3), [(3, Some((1, 3, true))), (0, Some((1, 0, true)))]);
        assert_eq!(run(0), [(0, Some((1, 0, true))), (0, Some((1, 0, true)))]);
    }

    /// A side whose walk passes the cap has no symbols, and the model is the same
    /// one that a model with symbols builds (they add nothing yet).
    #[test]
    fn a_side_over_the_walk_cap_collects_no_symbols() {
        let (repo, base, head) = reindent_at(&["a.rs"]);
        let opts = Options::default();
        let (with, _) =
            collected_after(|| build_model(repo.path(), &base, &head, None, &opts).unwrap());
        let (without, seen) = collected_after(|| {
            with_walk_cap(Some(0), || {
                build_model(repo.path(), &base, &head, None, &opts).unwrap()
            })
        });
        assert_eq!(seen, [(2_000_000, None), (2_000_000, None)]);
        assert_eq!(with.not_analyzed, without.not_analyzed);
    }

    /// Facts are read inside the parse that R56 charges, so the charge is the same
    /// with them and without them (a walk cap of 0 gives no facts): the same
    /// refusals, the same sides parsed, the same bytes served and callbacks.
    #[test]
    fn labels_do_not_change_the_parse_charge() {
        let other = |s: &str| s.replace("total", "other").replace("sum", "acc");
        let mut repo = RepoBuilder::new();
        repo.write("a.rs", COMPACT.as_bytes());
        repo.write("b.rs", other(COMPACT).as_bytes());
        let base = repo.commit("base");
        repo.write("a.rs", SPREAD.as_bytes());
        repo.write("b.rs", other(SPREAD).as_bytes());
        let head = repo.commit("head");
        let lens: u64 = [COMPACT, SPREAD]
            .iter()
            .map(|s| (s.len() + other(s).len()) as u64)
            .sum();
        assert!(
            served_for(Language::Rust, [COMPACT.as_bytes(), SPREAD.as_bytes()])
                > (COMPACT.len() + SPREAD.len()) as u64,
            "the lexer serves more than the length, so the first file tips the budget"
        );
        let run = |cap: Option<u64>, budget: u64| {
            let opts = Options {
                max_total_parse_bytes: budget,
                ..Options::default()
            };
            reset_parses();
            let m = with_walk_cap(cap, || {
                build_model(repo.path(), &base, &head, None, &opts).unwrap()
            });
            (
                m,
                sides_parsed(),
                SERVED_TOTAL.with(|c| c.get()),
                CALLBACKS_TOTAL.with(|c| c.get()),
            )
        };
        for budget in [lens, 1 << 20] {
            let (with, parses, served, callbacks) = run(None, budget);
            let (without, parses0, served0, callbacks0) = run(Some(0), budget);
            assert_eq!(with.not_analyzed, without.not_analyzed, "budget {budget}");
            assert_eq!(
                (parses, served, callbacks),
                (parses0, served0, callbacks0),
                "budget {budget}"
            );
            assert!(kinds_in(&with).contains(&ChangeKind::WhitespaceOnly));
            assert!(!kinds_in(&without).contains(&ChangeKind::WhitespaceOnly));
        }
        // The tight budget is a real bound: the second file is refused.
        let (m, parses, _, _) = run(None, lens);
        assert_eq!(
            parses, 3,
            "a.rs parses both sides, b.rs only its old side: the new side is refused"
        );
        assert_eq!(reasons_of(&m, "b.rs"), [Reason::ParseBudgetExceeded]);
    }

    const FN_B: &str = "fn beta(x: u32) -> u32 {\n    x * 2\n}\n";
    const FN_D: &str = "fn delta(x: u32) -> u32 {\n    x / 4\n}\n";

    /// Moves, groups and deviants are listed, by hunk, in order (R66).
    #[test]
    fn the_relations_list_moves_groups_and_deviants() {
        let inner = |s: &review_testkit::Scenario| {
            build_model_inner(
                s.repo.path(),
                &s.base,
                &s.head,
                None,
                &Options::default(),
                MAX_LOCK_BASELINE_BYTES,
            )
            .unwrap()
        };
        let path_of = |m: &Model, hunk: u32| -> String {
            let file = &m.files[m.hunks[hunk as usize].file];
            file.new_path.clone().or(file.old_path.clone()).unwrap()
        };

        // A group of twelve, and the deviant that has the removed side of it.
        let s = review_testkit::mechanical_group_with_deviant();
        let (m, rel) = inner(&s);
        assert!(rel.moves.is_empty());
        assert_eq!(rel.groups.len(), 1);
        let g = &rel.groups[0];
        assert_eq!((g.members.len(), g.files), (12, 12));
        assert!(g.members.windows(2).all(|w| w[0].hunk < w[1].hunk));
        for r in &g.members {
            let h = &m.hunks[r.hunk as usize];
            assert_eq!(h.change_kind, ChangeKind::Mechanical);
            assert_eq!(h.file as u32, r.file);
        }
        assert_eq!(g.deviants.len(), 1);
        assert_eq!(path_of(&m, g.deviants[0].hunk), "calls/c13.rs");
        assert_eq!(g.confidence_milli, 625);
        assert_eq!(
            m.hunks[g.deviants[0].hunk as usize].change_kind,
            ChangeKind::Edit
        );

        // Two moves across files, listed by the hunk they leave.
        let mut repo = RepoBuilder::new();
        let join = |a: &str, b: &str| format!("{a}\n{b}");
        let one = "fn one() {\n    ();\n}\n";
        repo.write("a.rs", join(one, FN_B).as_bytes());
        repo.write("b.rs", join(one, FN_D).as_bytes());
        repo.write("c.rs", one.as_bytes());
        repo.write("d.rs", one.as_bytes());
        let base = repo.commit("base");
        repo.write("a.rs", one.as_bytes());
        repo.write("b.rs", one.as_bytes());
        repo.write("c.rs", join(one, FN_D).as_bytes());
        repo.write("d.rs", join(one, FN_B).as_bytes());
        let head = repo.commit("head");
        let (m, rel) = inner(&review_testkit::Scenario { repo, base, head });
        assert!(rel.groups.is_empty());
        assert_eq!(rel.moves.len(), 2, "{:?}", rel.moves);
        assert!(rel.moves[0].from.hunk < rel.moves[1].from.hunk);
        for mv in &rel.moves {
            let (from, to) = (
                &m.hunks[mv.from.hunk as usize],
                &m.hunks[mv.to.hunk as usize],
            );
            assert_eq!((from.new_len, to.old_len), (0, 0));
            assert!(from.old_len > 0 && to.new_len > 0);
            assert_eq!(from.change_kind, ChangeKind::Moved);
            assert_eq!(to.change_kind, ChangeKind::Moved);
            assert!(mv.bytes > 0);
        }
        let route = |mv: &super::super::kinds::MovePair| {
            (path_of(&m, mv.from.hunk), path_of(&m, mv.to.hunk))
        };
        assert_eq!(route(&rel.moves[0]), ("a.rs".to_owned(), "d.rs".to_owned()));
        assert_eq!(route(&rel.moves[1]), ("b.rs".to_owned(), "c.rs".to_owned()));
    }

    /// Real pairs give changed symbols per file (R76): one entry for each file
    /// that has any, with the file's index and the index of its first hunk, and a
    /// pair seen under two paths shares one result.
    #[test]
    fn the_changed_symbols_of_real_pairs_are_kept_per_file() {
        let mut repo = RepoBuilder::new();
        let rs_old: &[u8] = b"fn alpha() {\n    one();\n}\nfn beta() {}\n";
        repo.write("a.rs", rs_old);
        repo.write(
            "b.py",
            b"def f():\n    return 1\n\nclass K:\n    def m(self):\n        pass\n",
        );
        repo.write("c.go", b"package main\nfunc g() {\n\tone()\n}\n");
        repo.write("d.rs", rs_old);
        let base = repo.commit("base");
        let rs_new: &[u8] = b"fn alpha() {\n    uno();\n}\nfn beta() {}\n";
        repo.write("a.rs", rs_new);
        repo.write(
            "b.py",
            b"def f():\n    return 2\n\nclass K:\n    def m(self):\n        pass\n",
        );
        repo.write("c.go", b"package main\nfunc g() {\n\tuno()\n}\n");
        repo.write("d.rs", rs_new);
        let head = repo.commit("head");
        let (m, rel) = build_model_inner(
            repo.path(),
            &base,
            &head,
            None,
            &Options::default(),
            MAX_LOCK_BASELINE_BYTES,
        )
        .unwrap();
        assert_eq!(m.hunks.len(), 4);
        // The files are a.rs, b.py, c.go and d.rs: the Go file has no symbols.
        let got: Vec<(u32, u32, usize)> = rel
            .changed
            .iter()
            .map(|f| (f.file, f.hunk_base, f.changes.changed.len()))
            .collect();
        assert_eq!(got, [(0, 0, 1), (1, 1, 1), (3, 3, 1)]);
        let one = |i: usize| &rel.changed[i].changes.changed[0];
        for i in 0..3 {
            let c = one(i);
            assert_eq!(
                (c.def, c.side, c.state, c.hunks.clone()),
                (0, Side::Added, SymState::Modified, vec![(0, Via::Overlap)])
            );
        }
        assert!(Rc::ptr_eq(&rel.changed[0].changes, &rel.changed[2].changes));
        // Their nodes are symbol nodes (R77), one for each file: the repository
        // has no docs, so no node is a doc.
        assert_eq!(m.nodes.len(), 3, "{:?}", m.nodes);
        assert!(
            m.nodes
                .iter()
                .all(|n| n.kind == super::super::graph::NodeKind::ChangedSymbol)
        );
    }

    /// `n` Rust files `f0.rs`, ... each a chain of 100 nested constants (a
    /// constant has no body, so its whole extent is its header) with 20 hunks
    /// at the innermost level: 2,000 links for each file.
    fn header_chain_repo(n: usize) -> (RepoBuilder, String, String) {
        let file = |tag: &str, edit: bool| {
            let mut s = String::new();
            for i in 0..100 {
                s.push_str(&format!("const {tag}{i}: u8 = {{\n"));
            }
            for j in 0..40 {
                let v = if edit && j % 2 == 0 { 2 } else { 1 };
                s.push_str(&format!("    {v};\n"));
            }
            s.push_str("    0\n");
            for _ in 0..100 {
                s.push_str("};\n");
            }
            s
        };
        let mut repo = RepoBuilder::new();
        for k in 0..n {
            repo.write(
                format!("f{k}.rs"),
                file(&format!("C{k}_"), false).as_bytes(),
            );
        }
        let base = repo.commit("base");
        for k in 0..n {
            repo.write(format!("f{k}.rs"), file(&format!("C{k}_"), true).as_bytes());
        }
        let head = repo.commit("head");
        (repo, base, head)
    }

    /// The links of the whole model are bounded, not only those of each file:
    /// past the room, a file gets none and says it was cut.
    #[test]
    fn the_links_of_a_model_are_bounded() {
        use super::MODEL_LINKS;
        let (repo, base, head) = header_chain_repo(6);
        let run = |room: Option<usize>| {
            MODEL_LINKS.with(|c| c.set(room));
            let got = build_model_inner(
                repo.path(),
                &base,
                &head,
                None,
                &Options::default(),
                MAX_LOCK_BASELINE_BYTES,
            )
            .unwrap()
            .1;
            MODEL_LINKS.with(|c| c.set(None));
            got
        };
        let links = |rel: &super::Relations| -> usize {
            rel.changed
                .iter()
                .flat_map(|f| &f.changes.changed)
                .map(|c| c.hunks.len())
                .sum()
        };
        let cut = |rel: &super::Relations| rel.changed.iter().any(|f| f.changes.cut);
        let free = run(None);
        assert_eq!((links(&free), cut(&free)), (6 * 2_000, false));
        let tight = run(Some(5_000));
        assert_eq!((links(&tight), cut(&tight)), (5_000, true));
        // The files after the one that ran out are still listed, with the cut.
        assert_eq!(tight.changed.len(), 6);
        let exact = run(Some(12_000));
        assert_eq!((links(&exact), cut(&exact)), (12_000, false));
    }

    /// A file whose only changed definition has a name over 256 bytes has no
    /// symbol, and is still listed with the flag, so the graph can say why.
    #[test]
    fn a_file_with_a_skipped_name_is_listed_with_the_flag() {
        let mut repo = RepoBuilder::new();
        let text = |v: u8| format!("fn {}() {{\n    {v};\n}}\n", "n".repeat(300));
        repo.write("long.rs", text(1).as_bytes());
        repo.write("short.rs", b"fn a() {\n    1;\n}\n");
        let base = repo.commit("base");
        repo.write("long.rs", text(2).as_bytes());
        repo.write("short.rs", b"fn a() {\n    2;\n}\n");
        let head = repo.commit("head");
        let (_, rel) = build_model_inner(
            repo.path(),
            &base,
            &head,
            None,
            &Options::default(),
            MAX_LOCK_BASELINE_BYTES,
        )
        .unwrap();
        // long.rs is file 0 and short.rs file 1.
        let got: Vec<(u32, usize, bool)> = rel
            .changed
            .iter()
            .map(|f| (f.file, f.changes.changed.len(), f.changes.names_skipped))
            .collect();
        assert_eq!(got, [(0, 0, true), (1, 1, false)]);
    }

    // ---- M1.5b Task 31: the codes the builder derives (R81) ----

    /// A side whose walk fails has no symbols, and the graph says so; a model
    /// whose walks finish does not.
    #[test]
    fn a_side_whose_walk_failed_sets_symbols_walk() {
        let (repo, base, head) = reindent_at(&["a.rs"]);
        let opts = Options::default();
        let with = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        assert!(with.graph.incomplete.is_empty(), "{:?}", with.graph);
        assert_eq!(with.nodes.len(), 1, "the function that was reindented");
        let without = with_walk_cap(Some(0), || {
            build_model(repo.path(), &base, &head, None, &opts).unwrap()
        });
        assert_eq!(without.graph.incomplete, ["symbols_walk"]);
        assert!(without.nodes.is_empty());
    }

    /// The links of the whole model run out: the graph says `symbols_links`,
    /// and no more than the room is linked.
    #[test]
    fn the_model_link_budget_sets_symbols_links() {
        use super::MODEL_LINKS;
        let (repo, base, head) = header_chain_repo(6);
        let run = |room: Option<usize>| {
            MODEL_LINKS.with(|c| c.set(room));
            let m = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
            MODEL_LINKS.with(|c| c.set(None));
            m
        };
        let free = run(None);
        assert!(free.graph.incomplete.is_empty(), "{:?}", free.graph);
        let tight = run(Some(5_000));
        assert_eq!(tight.graph.incomplete, ["symbols_links"]);
        assert!(tight.edges.len() < free.edges.len());
    }
}
