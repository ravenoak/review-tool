//! `build_model`: reads the diff, classifies each file and assembles the model.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use super::classify::{Flag, classify_files, finish_config, hunk_flags, with_content_flags};
use super::flags::{
    LockBaselineBudget, MAX_LOCK_BASELINE_BYTES, baseline_is_old, empty_baseline_flag,
    exact_into_lock, hunk_content_flags, is_cargo_lock, lock_baseline, lock_new_source,
    lock_not_compared, read_head_attrs,
};
use super::rules::read_rule_sources;
use super::{
    Model, ModelFile, ModelHunk, NotAnalyzed, Reason, Revisions, Rules, SCHEMA_VERSION,
    analyzer_version, change_kind_of, is_binary, is_lfs_pointer,
};
use crate::changes::{entry_lies, mode_kind, validate};
use crate::linediff::LineHunk;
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
#[derive(Default)]
struct Work {
    hunks_used: usize,
    hunks_spent: bool,
    diff_bytes_used: u64,
    diff_spent: bool,
    diff_lines_used: u64,
    work_spent: bool,
    pairs: HashMap<(Option<gix::ObjectId>, Option<gix::ObjectId>), Rc<Pair>>,
    /// The `lockfile_new_source` answer of a blob renamed exactly into a
    /// `Cargo.lock` name, by blob id: it reads and parses the blob once.
    empty_baseline: HashMap<gix::ObjectId, bool>,
    /// The bytes parsed for those answers, against `MAX_LOCK_BASELINE_BYTES`.
    lock_budget: LockBaselineBudget,
}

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
    })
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
    let mut work = Work {
        lock_budget: LockBaselineBudget::new(lock_cap),
        ..Work::default()
    };
    for (index, c) in changes.iter().enumerate() {
        let unit = analyze(&repo, c, opts, &mut work)?;
        for reason in &unit.reasons {
            not_analyzed.push((display_path(c).to_vec(), *reason, index));
        }
        // The rename search was cut short: an added or deleted file may be the
        // other half of a rename that was not found.
        if stats.rename_limit_exceeded && matches!(c.status, Status::Added | Status::Deleted) {
            not_analyzed.push((display_path(c).to_vec(), Reason::RenameLimitExceeded, index));
        }

        let file = model_file(c);
        let zero_line = unit.hunks.is_empty();
        // A `Cargo.lock` that was not compared is flagged too (R50).
        let lock_flag = unit.lock_new_source
            || (zero_line && lock_not_compared(c.new_path.as_deref(), &c.old_oid, &c.new_oid));
        let content_flags = unit.flags;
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
        for (j, ((h, fingerprint), id)) in line_hunks.iter().zip(fingerprints).zip(ids).enumerate()
        {
            let mut extra = content_flags.get(j).cloned().unwrap_or_default();
            if lock_flag {
                extra.push(Flag::LockfileNewSource);
            }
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
                flags: with_content_flags(
                    hunk_flags(&classified.files[index], config_error),
                    &extra,
                ),
            });
        }
        files.push(file);
    }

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

    Ok(Model {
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
        not_analyzed,
    })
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
}
