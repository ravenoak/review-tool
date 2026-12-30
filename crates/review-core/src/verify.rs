//! The verifier for I1: everything shown adds up to the raw diff.
//!
//! `check_conservation` is handed a model that may be tampered or hostile. It
//! never trusts it: it rejects, it never panics, and it allocates and loops only
//! in proportion to data that is already in memory or to the repository. Every
//! failure is an `Error::Conservation` whose message starts with a stable short
//! code, the name of the check that failed (see `check_conservation`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use crate::changes::{Sides, changed_sides, entry_lies, mode_kind, validate};
use crate::linediff::{LineHunk, lines};
use crate::model::classify::{Flag, classify_files, finish_config, hunk_flags, with_content_flags};
use crate::model::flags::{
    LockBaselineBudget, MAX_LOCK_BASELINE_BYTES, baseline_is_old, empty_baseline_flag,
    exact_into_lock, hunk_content_flags, is_cargo_lock, lock_baseline, lock_new_source,
    lock_not_compared, read_head_attrs,
};
use crate::model::kinds::kind_allowed;
use crate::model::language::{language_for_path, unsupported_language};
use crate::model::rules::read_rule_sources;
use crate::model::{
    ChangeKind, ModelFile, ModelHunk, Reason, change_kind_of, is_binary, is_lfs_pointer,
};
use crate::repo::is_full_oid_hex;
use crate::{Error, Model, Options, Repo, apply_hunks, build_model, validate_hunks};

mod graph_checks;
#[cfg(test)]
mod graph_tests;

#[cfg(test)]
thread_local! {
    /// How many times `check_conservation` called `apply_hunks` on this thread.
    pub(crate) static APPLY_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many blobs `check_conservation` read on this thread.
    pub(crate) static BLOB_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `apply_hunks`, counted in tests so that a test can show it is never reached
/// with hunks that were not validated.
fn apply(old: &[u8], new: &[u8], hunks: &[LineHunk]) -> Vec<u8> {
    #[cfg(test)]
    APPLY_CALLS.with(|c| c.set(c.get() + 1));
    apply_hunks(old, new, hunks)
}

fn fail(code: &str, at: impl std::fmt::Display) -> Error {
    Error::Conservation(format!("{code} ({at})"))
}

fn is_zero(h: &ModelHunk) -> bool {
    (h.old_start, h.old_len, h.new_start, h.new_len) == (0, 0, 0, 0)
}

/// Lowercase hex to bytes, or `None` if it is not that.
pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    s.as_bytes()
        .chunks(2)
        .map(|pair| Some(digit(pair[0])? * 16 + digit(pair[1])?))
        .collect()
}

/// Checks the model against the repository and fails with
/// `Error::Conservation` if it does not account for the raw diff exactly.
///
/// The checks run in this order, cheap ones first. The message starts with the
/// code, then the position in parentheses.
///
/// 1. Structure, which reads nothing from the repository (it is opened first
///    only to learn how long an object id is for its hash):
///    `rules_oids` (no rules commit, more than three, or a repeat, R41), `revision_format`
///    (a revision, merge base or rules oid that is not a full lowercase object id), `hunk_count` (more
///    line hunks than `max_hunks`; zero-line hunks are not counted, R27),
///    `hunk_file_range`, `hunk_order` (not sorted by file and start),
///    `hunk_missing` (a file with no hunk), `hunk_zero_mix` (a zero-line hunk
///    next to another hunk of the file, R3), `hunk_duplicate_id`.
/// 2. Tree completeness, with the paths the model names: `path_hex`,
///    `files_unsorted`, `path_duplicate`, and `path_set` (the old and new
///    paths of the file units differ from the paths a plain two-tree diff
///    without rename tracking lists). The same diff gives the modes: a file
///    with no line hunks must have them (`mode_mismatch`, step 3).
/// 3. `not_analyzed` against the files, with no repository read:
///    `not_analyzed_file` (an index out of range), `not_analyzed_path` (the
///    path is not the one that names that file) and `not_analyzed_hex` (the
///    path bytes are not the file's).
///    The graph (R74, `verify/graph_checks.rs`) is checked next, from the model
///    alone, with every count read before the list it measures is walked:
///    `graph_order` (nodes, edges and `graph.incomplete` strictly sorted, the
///    last from the known set), `graph_self_edge`, `graph_provenance` (the one
///    table, `provenance_allowed`), `graph_endpoint` (kinds of endpoint and
///    `scope` fit the edge kind; each endpoint exists), `graph_span` (at most
///    nine edges for each hunk of the model plus the `moved_from` edges the old
///    lines allow, 50,000 at most; 64 spans an edge; the side is the one
///    `span_side` gives; each span inside its hunk), `graph_edge_count` (at most
///    64 `uses` edges out of a node and into a node), `graph_doc` (a node is used,
///    its path and id are its bytes', its state follows the files; the hex of a
///    path is bounded before it is decoded) and `graph_symbol` (a symbol node: at
///    most 20,000 of a kind, the name at most 256 bytes and the escape of its
///    hex, the language of its path, a kind of that language, `removed` on the old
///    side only, one line or more, a changed symbol in a changed file) and
///    `graph_clause` (M3.1, R99: at most 20,000 clause nodes, 50,000 `in_clause`
///    edges and 8 MiB of the strings the nodes repeat, each counted before any is
///    read; each node's fields, headings and span against its file; each edge
///    from a hunk of the file of its clause, whose lines meet the span, with
///    that one span as its evidence) and `graph_match` (M3.2: the `clause_matches`
///    edges, at most half as many as the clause nodes, counted before any is
///    read; each from a head clause to a base clause of one file, or of two files
///    only as the exact move; the score, the provenance and `text_equal` agree
///    with each other and with the two text digests; the kinds pair as the
///    matcher's gate does; what `via` and `ambiguous` allow; the evidence is the
///    base span and the head span; a clause is in one match at most; a hunk meets
///    one end at least. Which clauses pair is the recompute's).
/// 4. Per file, from the blobs named by the model. A file with one zero-line
///    hunk must have no line changes (`zero_line_changed`): equal bytes, or a
///    symlink, submodule, bad-object, over-cap, binary or LFS-pointer file, or a claimed
///    `hunk_cap_exceeded`, `diff_budget_exceeded` or `diff_work_exceeded`. After a file that claims
///    `hunk_cap_exceeded`, a file with line hunks is `hunk_after_cap` and a
///    changed text file with none that does not claim it is `cap_missing`. After
///    a file that claims `diff_budget_exceeded` (the cap not spent first), a file
///    with line hunks is `hunk_after_budget` and a changed text file with none
///    that does not claim the budget is `budget_missing`. After a file that
///    claims `diff_work_exceeded` (neither of the others spent first, R36), a
///    file with line hunks is `hunk_after_work` and a changed text file with
///    none that does not claim it is `work_missing`. An `unsupported_language`
///    entry that the path, the content kind and the hunks of the model do not
///    allow is `parse_reason_mismatch` (R58, R59); `parse_error` and
///    `parse_budget_exceeded` are left to the recompute, because they hide
///    nothing, and none of the three excuses a file with no line hunks. A
///    file with line hunks:
///    `special_file`, `blob_oid`, `blob_unreadable`, `blob_too_large`, the
///    hunk problems of `validate_hunks` (`hunk_empty`, `hunk_range`,
///    `hunk_overlap`, `hunk_shift`, `hunk_tail`), and `reconstruct` (applying
///    the hunks to the old text does not give the new text, or the swapped
///    hunks do not give the old text back). `apply_hunks` runs only on hunks
///    that passed `validate_hunks`. Then, from the same blobs, each side of a
///    file read once: `graph_move_bytes` (the old and new span of each
///    `moved_from` item pair hold equal bytes once trimmed), `graph_symbol` (the
///    range of a symbol inside the lines of its side, and its id the hash of its
///    own fields for some ordinal the text allows, within a budget of hashes;
///    what the budget leaves is the recompute's) and `graph_uses_text` (the line
///    of each evidence span of a `uses` edge holds the bytes of the target's
///    name, within a budget of bytes read). That is proof that the bytes occur
///    on the line, not that the line is a use: a comment, a definition or a
///    longer name passes. A side whose blob is not reachable is skipped.
/// 5. The rule sources, `config.error`, and the tier and flags of each hunk,
///    recomputed from the model's own paths with the function the engine uses
///    (R40 to R46): `rules_oids`, `config_error_mismatch`, `tier_mismatch`,
///    `change_kind_mismatch`, `confidence_mismatch`, `content_kind_mismatch`,
///    `flags_mismatch`.
/// 6. `recompute`: `build_model` over the revisions the model records (not
///    ref names) must give a model equal to this one. This catches everything
///    the checks above cannot see: fingerprints, ids, modes, oids of files
///    without line hunks, `not_analyzed`, the config.
///
/// An invalid `Options` is `Error::Usage`; a repository that cannot be opened,
/// or revisions it does not hold, are the errors `Repo` gives (exit 2, not 1).
pub fn check_conservation(repo_path: &Path, model: &Model, opts: &Options) -> Result<(), Error> {
    validate(opts)?;
    // Opened first only to learn the length of an object id for this
    // repository's hash. The structure checks read nothing from it.
    let repo = Repo::open(repo_path)?;
    independent_checks(&repo, model, opts)?;
    recompute(repo_path, model, opts)
}

/// Steps 1 to 4: everything that does not rebuild the model. Its own function
/// so that a test can show that a check fails on a tampered model by itself,
/// and not only because the recompute (step 5) would refuse the model anyway.
fn independent_checks(repo: &Repo, model: &Model, opts: &Options) -> Result<(), Error> {
    independent_checks_with_lock_cap(repo, model, opts, MAX_LOCK_BASELINE_BYTES)
}

/// `independent_checks` with the exact-rename baseline budget given, for tests.
fn independent_checks_with_lock_cap(
    repo: &Repo,
    model: &Model,
    opts: &Options,
    lock_cap: u64,
) -> Result<(), Error> {
    check_structure(model, opts, repo.hex_len())?;
    let modes = check_paths(repo, model, opts)?;
    check_not_analyzed(model)?;
    graph_checks::check_graph(model)?;
    let content = check_files(repo, model, opts, &modes, lock_cap)?;
    graph_checks::check_graph_bytes(repo, model, opts)?;
    // After `check_files`: a file that lost its hunks to a claim is refused there
    // first, with the code it always had.
    check_parse_reasons(model)?;
    check_classification(repo, model, opts, &content)?;
    // After the kinds of the hunks are vouched for: a clause node is in a file of
    // content kind `governance`.
    graph_checks::check_clause_kinds(model)?;
    // Last of the model-only checks: `test_links` is judged against the files, the
    // hunks and the reasons that the checks above have vouched for, and a model
    // that fails one of them says that code first.
    graph_checks::check_test_links(model)?;
    // After the hunks and the edges are vouched for: a cohort is a claim about
    // both.
    graph_checks::check_cohort(model)
}

/// Step 5: the rule sources, the tiers, the flags and `config.error` (R40 to
/// R44), recomputed from the model's own paths and the rules read from the
/// repository by the shared reader, and not from any field the classification
/// produces. A tier or flag the model lacks is a failure, so no tampering can
/// hide attention (P4). `config.error` is the rules commit's own error, or
/// `glob_work_exceeded` if the meter, run over the model's files in their
/// order, is spent. Codes: `rules_oids` (the list is not the one the commits
/// and `--rules` give), `config_error_mismatch`, `tier_mismatch`,
/// `change_kind_mismatch` (ADR 0011, R67: `edit` and `renamed` must equal what
/// the model's own file fields give; `moved`, `whitespace_only` and `mechanical`
/// need an eligible hunk with lines, `whitespace_only` a Rust path and `moved` a
/// Rust or Python path, by the new path, else the old one; `whitespace_only` and
/// `moved` also need a hunk that is not `generated` or `lockfile` in a file with no
/// note in `not_analyzed` but `rename_limit_exceeded`), `confidence_mismatch`
/// (`confidence_milli` is present exactly on `mechanical` hunks and is at most
/// 1000), `content_kind_mismatch` (the kind of the path that names the file,
/// R46) and `flags_mismatch`.
///
/// The commits are resolved from the recorded revisions and the merge base is
/// computed again, not read from the model. Linear in the files and hunks of the
/// model, plus the rule sources, which have a size bound of their own.
fn check_classification(
    repo: &Repo,
    model: &Model,
    opts: &Options,
    content: &[Vec<Flag>],
) -> Result<(), Error> {
    let base = repo.resolve_commit(&model.revisions.base)?;
    let head = repo.resolve_commit(&model.revisions.head)?;
    let merge_base = repo.merge_base(base, head)?;
    // Only an explicit rules commit is taken from the model (R6); the others
    // come from the repository.
    let rules = if model.rules.explicit {
        repo.resolve_commit(&model.rules.oids[0])?
    } else {
        base
    };
    let sources = read_rule_sources(repo, rules, base, merge_base, model.rules.explicit, opts)?;
    let expected: Vec<String> = sources.oids.iter().map(|o| o.to_string()).collect();
    if model.rules.oids != expected {
        return Err(fail(
            "rules_oids",
            "not the rule sources of these revisions",
        ));
    }

    let mut paths = Vec::with_capacity(model.files.len());
    for (i, f) in model.files.iter().enumerate() {
        paths.push(file_paths(f, i)?);
    }
    let attrs = read_head_attrs(repo, head, opts);
    let classified = classify_files(
        &sources.rules,
        &attrs,
        opts.max_glob_work,
        paths
            .iter()
            .map(|(old, new)| (old.as_deref(), new.as_deref())),
    );
    let mut config = sources.config;
    let config_error = finish_config(&mut config, classified.work_exceeded);
    if model.config.error != config.error {
        // The message names the computed error, never the model's own text.
        return Err(fail(
            "config_error_mismatch",
            format!("expected {}", config.error.as_deref().unwrap_or("none")),
        ));
    }
    // A file whose note stops the proofs takes no `whitespace_only` and no `moved`
    // (R67). `rename_limit_exceeded` keeps the proofs.
    let unproven = claimed(model, |r| r != Reason::RenameLimitExceeded);
    for (i, h) in model.hunks.iter().enumerate() {
        // `hunk_file_range` was checked with the structure.
        let Some(file) = classified.files.get(h.file) else {
            return Err(fail("hunk_file_range", format!("hunk {i}")));
        };
        if h.tier != file.tier {
            return Err(fail("tier_mismatch", format!("hunk {i}")));
        }
        // The change kind is read from the model's own file fields; the oids and
        // modes of a file with no line hunks were checked against the tree in
        // step 4 (`oid_mismatch`, `mode_mismatch`), and the recompute checks the
        // rest.
        let model_file = model
            .files
            .get(h.file)
            .ok_or_else(|| fail("hunk_file_range", format!("hunk {i}")))?;
        // `edit` and `renamed` come from the file's fields. The three labels are
        // allowed only where R61 and R67 say; whether one is true is the
        // recompute's to decide.
        let kind_ok = match h.change_kind {
            ChangeKind::Edit | ChangeKind::Renamed => {
                h.change_kind == change_kind_of(model_file, is_zero(h))
            }
            kind => kind_allowed(
                kind,
                h,
                model_file,
                is_zero(h),
                unproven.get(h.file).copied().unwrap_or(true),
            ),
        };
        if !kind_ok {
            return Err(fail("change_kind_mismatch", format!("hunk {i}")));
        }
        // A confidence belongs to `mechanical` hunks only, from 0 to 1000.
        let confidence_ok = match (h.change_kind, h.confidence_milli) {
            (ChangeKind::Mechanical, Some(c)) => c <= 1000,
            (ChangeKind::Mechanical, None) => false,
            (_, c) => c.is_none(),
        };
        if !confidence_ok {
            return Err(fail("confidence_mismatch", format!("hunk {i}")));
        }
        if h.content_kind != file.content_kind {
            return Err(fail("content_kind_mismatch", format!("hunk {i}")));
        }
        // The flags of the path, the config and the head attributes, and the
        // flags the verifier found itself in the lines and the lockfile of
        // step 4 (`content`), for the very same function the engine runs.
        let own = content.get(i).map(Vec::as_slice).unwrap_or_default();
        if h.flags != with_content_flags(hunk_flags(file, config_error), own) {
            return Err(fail("flags_mismatch", format!("hunk {i}")));
        }
    }
    Ok(())
}

/// Step 1. Linear in the size of the model, which is in memory already.
fn check_structure(model: &Model, opts: &Options, hex_len: usize) -> Result<(), Error> {
    // The rules commit, the merge base and, when explicit, `base`: at most
    // three, without repeats (R41). Which ones they are is the recompute's.
    let oids = &model.rules.oids;
    if oids.is_empty()
        || oids.len() > 3
        || oids.iter().enumerate().any(|(i, o)| oids[..i].contains(o))
    {
        return Err(fail("rules_oids", oids.len()));
    }
    let mut revisions = vec![
        ("base", &model.revisions.base),
        ("head", &model.revisions.head),
        ("merge_base", &model.revisions.merge_base),
    ];
    revisions.extend(oids.iter().map(|o| ("rules", o)));
    for (name, rev) in revisions {
        if !is_full_oid_hex(rev, hex_len) {
            return Err(fail("revision_format", name));
        }
    }

    // Before any set or vector is sized from the hunks: the line hunks are
    // bounded by the options, and the zero-line hunks by one per file (below).
    let line_hunks = model.hunks.iter().filter(|h| !is_zero(h)).count();
    if line_hunks > opts.max_hunks {
        return Err(fail("hunk_count", line_hunks));
    }

    // Per file: (line hunks, zero-line hunks).
    let mut shape = vec![(0usize, 0usize); model.files.len()];
    let mut previous: Option<&ModelHunk> = None;
    for (i, h) in model.hunks.iter().enumerate() {
        let Some(slot) = shape.get_mut(h.file) else {
            return Err(fail("hunk_file_range", format!("hunk {i}")));
        };
        if previous.is_some_and(|p| (h.file, h.old_start) < (p.file, p.old_start)) {
            return Err(fail("hunk_order", format!("hunk {i}")));
        }
        previous = Some(h);
        if is_zero(h) {
            slot.1 += 1;
        } else {
            slot.0 += 1;
        }
    }
    for (file, (line, zero)) in shape.into_iter().enumerate() {
        if line + zero == 0 {
            return Err(fail("hunk_missing", format!("file {file}")));
        }
        // A file is its line hunks, or exactly one zero-line hunk (R3).
        if zero > 0 && (line > 0 || zero > 1) {
            return Err(fail("hunk_zero_mix", format!("file {file}")));
        }
    }

    let mut ids = HashSet::with_capacity(model.hunks.len());
    for (i, h) in model.hunks.iter().enumerate() {
        if !ids.insert(h.id.as_str()) {
            return Err(fail("hunk_duplicate_id", format!("hunk {i}")));
        }
    }
    Ok(())
}

/// A path as raw bytes, absent for the side a file does not have.
type RawPath = Option<Vec<u8>>;

/// The old and new paths of a file unit, decoded from the exact bytes the
/// model carries. The escaped text next to them is for people.
fn file_paths(f: &ModelFile, index: usize) -> Result<(RawPath, RawPath), Error> {
    let decode = |hex: &Option<String>| match hex.as_deref().map(unhex) {
        None => Ok(None),
        Some(Some(bytes)) => Ok(Some(bytes)),
        Some(None) => Err(fail("path_hex", format!("file {index}"))),
    };
    let (old, new) = (
        decode(&f.old_path_bytes_hex)?,
        decode(&f.new_path_bytes_hex)?,
    );
    if old.is_none() && new.is_none() {
        return Err(fail("path_hex", format!("file {index}")));
    }
    Ok((old, new))
}

/// Step 2: tree completeness (ADR 0009, b). Returns the modes of the changed
/// paths from the same diff, for the per-file checks.
fn check_paths(repo: &Repo, model: &Model, opts: &Options) -> Result<Sides, Error> {
    let base = repo.resolve_commit(&model.revisions.base)?;
    let head = repo.resolve_commit(&model.revisions.head)?;
    let merge_base = repo.merge_base(base, head)?;
    let modes = changed_sides(repo, merge_base, head, opts)?;

    let mut named: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut previous: Option<(Vec<u8>, Option<Vec<u8>>)> = None;
    for (i, f) in model.files.iter().enumerate() {
        let (old, new) = file_paths(f, i)?;
        // Sorted as `file_changes` sorts: by the new path, else the old one,
        // then by the old path.
        let key = (
            new.clone().or_else(|| old.clone()).unwrap_or_default(),
            old.clone(),
        );
        if previous.as_ref().is_some_and(|p| key < *p) {
            return Err(fail("files_unsorted", format!("file {i}")));
        }
        previous = Some(key);
        // A path belongs to one file unit.
        let own: BTreeSet<Vec<u8>> = old.into_iter().chain(new).collect();
        for path in own {
            if !named.insert(path) {
                return Err(fail("path_duplicate", format!("file {i}")));
            }
        }
    }
    if named.len() != modes.len() || !named.iter().eq(modes.keys()) {
        return Err(fail(
            "path_set",
            format!("{} named, {} changed", named.len(), modes.len()),
        ));
    }
    Ok(modes)
}

/// `not_analyzed` names each file by its index and its path bytes (#17). The
/// index must be in range (`not_analyzed_file`), the escaped path must be the
/// one that names that file, the new path else the old one
/// (`not_analyzed_path`), and the hex must be the exact bytes of that path
/// (`not_analyzed_hex`), compared with what the file carries and not with the
/// entry's own text. Runs after `check_paths`, which has vouched for the hex of
/// every file. Which reasons a file has is the recompute's to check.
fn check_not_analyzed(model: &Model) -> Result<(), Error> {
    for (i, n) in model.not_analyzed.iter().enumerate() {
        let Some(f) = model.files.get(n.file) else {
            return Err(fail("not_analyzed_file", format!("entry {i}")));
        };
        if n.path != shown_path(f, n.file)? {
            return Err(fail("not_analyzed_path", format!("entry {i}")));
        }
        let bytes = f
            .new_path_bytes_hex
            .as_ref()
            .or(f.old_path_bytes_hex.as_ref());
        if bytes != Some(&n.path_bytes_hex) {
            return Err(fail("not_analyzed_hex", format!("entry {i}")));
        }
    }
    Ok(())
}

/// `unsupported_language` is decided from the model alone: the path that names
/// the file, the content kind its hunks carry and whether it has line hunks, with
/// the engine's own function (`parse_reason_mismatch`). Linear in the model. It
/// cannot see whether the text is UTF-8, and the recompute does. `parse_error`
/// and `parse_budget_exceeded` depend on running the parser, so the recompute
/// alone checks them, and that is deliberate (R59): a wrong one changes no line.
/// A missing one is caught the same way. None of the three excuses a file that
/// has no line hunks: only `check_files` accepts a zero-line hunk, and it reads
/// the three bounds and nothing else.
fn check_parse_reasons(model: &Model) -> Result<(), Error> {
    // Per file: the kind of its first hunk, and whether it has a line hunk.
    let mut shape: Vec<Option<(crate::ContentKind, bool)>> = vec![None; model.files.len()];
    for h in &model.hunks {
        if let Some(slot) = shape.get_mut(h.file) {
            slot.get_or_insert((h.content_kind, false)).1 |= !is_zero(h);
        }
    }
    for (i, n) in model.not_analyzed.iter().enumerate() {
        if n.reason != Reason::UnsupportedLanguage {
            continue;
        }
        let (Some(f), Some(Some((kind, lines)))) = (model.files.get(n.file), shape.get(n.file))
        else {
            return Err(fail("parse_reason_mismatch", format!("entry {i}")));
        };
        let (old, new) = file_paths(f, n.file)?;
        let path = new.or(old).unwrap_or_default();
        if !unsupported_language(*kind, language_for_path(&path), *lines) {
            return Err(fail("parse_reason_mismatch", format!("entry {i}")));
        }
    }
    Ok(())
}

/// The object id a model names for one side of a file, if it names one. An id
/// that is not a full lowercase id for the repository's hash is `blob_oid`.
fn parse_oid(
    repo: &Repo,
    oid: &Option<String>,
    file: usize,
) -> Result<Option<gix::ObjectId>, Error> {
    let Some(hex) = oid else {
        return Ok(None);
    };
    is_full_oid_hex(hex, repo.hex_len())
        .then(|| gix::ObjectId::from_hex(hex.as_bytes()).ok())
        .flatten()
        .map(Some)
        .ok_or_else(|| fail("blob_oid", format!("file {file}")))
}

/// Whether the tree entry of one side of a file lies about its object (R34):
/// the mode names a kind of object and the repository holds another. Decided
/// from the object header, the same fact the engine uses and no claim of the
/// model, and nothing is read. A mode that does not parse is not a lie here,
/// and the recompute rejects the model. A missing object is `blob_unreadable`.
fn side_lies(
    repo: &Repo,
    mode: &Option<String>,
    oid: &Option<String>,
    file: usize,
) -> Result<bool, Error> {
    let Some(mode) = mode.as_deref().and_then(|m| u16::from_str_radix(m, 8).ok()) else {
        return Ok(false);
    };
    let Some(id) = parse_oid(repo, oid, file)? else {
        return Ok(false);
    };
    entry_lies(repo, mode, id).map_err(|_| fail("blob_unreadable", format!("file {file}")))
}

/// The blob a model names, if it names one: its id and its size from the
/// object header. A missing object, or one that is not a blob, is an
/// `Error::Git` there: the model named it, so the model is what is wrong.
fn side_size(
    repo: &Repo,
    oid: &Option<String>,
    file: usize,
) -> Result<Option<(gix::ObjectId, u64)>, Error> {
    let Some(id) = parse_oid(repo, oid, file)? else {
        return Ok(None);
    };
    let size = repo
        .blob_size(id)
        .map_err(|_| fail("blob_unreadable", format!("file {file}")))?;
    Ok(Some((id, size)))
}

/// The bytes of one side of a file: nothing if the side is absent. The blob is
/// read only after its size, from the object header, passed the cap.
fn read_side(
    repo: &Repo,
    oid: &Option<String>,
    opts: &Options,
    file: usize,
) -> Result<Vec<u8>, Error> {
    let Some((id, size)) = side_size(repo, oid, file)? else {
        return Ok(Vec::new());
    };
    if size > opts.max_blob_bytes {
        return Err(fail("blob_too_large", format!("file {file}")));
    }
    #[cfg(test)]
    BLOB_READS.with(|c| c.set(c.get() + 1));
    repo.read_blob(id)
        .map_err(|_| fail("blob_unreadable", format!("file {file}")))
}

/// A symlink or a submodule on either side, by the kind of the mode (the same
/// reading as the engine, `mode_kind`). These are never analyzed, so they
/// never have line hunks, and nothing is read for them: a gitlink's id is not
/// in the object store, and a symlink is never followed. A mode that does not
/// parse is not special here, and the recompute rejects the model.
fn is_special(f: &ModelFile) -> bool {
    use gix::objs::tree::EntryKind::{Commit, Link};
    let special = |mode: &Option<String>| {
        mode.as_deref()
            .and_then(|m| u16::from_str_radix(m, 8).ok())
            .is_some_and(|m| matches!(mode_kind(m), Commit | Link))
    };
    special(&f.old_mode) || special(&f.new_mode)
}

/// The files the model says lost their line hunks to the hunk cap, the diff
/// budget or the line bound, by file index (`not_analyzed.file`, #50). These reasons
/// cannot be derived from a single file (they depend on the files before it),
/// so they are read from the model, and the recompute checks the claim. What the
/// order of files says about them is checked here (see `check_files`).
struct Claims {
    hunk_cap: Vec<bool>,
    diff_budget: Vec<bool>,
    diff_work: Vec<bool>,
}

impl Claims {
    fn hunk_cap(&self, file: usize) -> bool {
        self.hunk_cap.get(file).copied().unwrap_or(false)
    }

    fn diff_budget(&self, file: usize) -> bool {
        self.diff_budget.get(file).copied().unwrap_or(false)
    }

    fn diff_work(&self, file: usize) -> bool {
        self.diff_work.get(file).copied().unwrap_or(false)
    }
}

/// The ids of the two blobs of a file, either of which may be absent.
type PairKey = (Option<gix::ObjectId>, Option<gix::ObjectId>);

/// The verified hunks of a blob pair, the content flags of each hunk, and, for
/// each baseline a path named `Cargo.lock` has asked for, whether the new text
/// has a source the baseline lacks (`[0]`: no baseline, the old path is not a
/// `Cargo.lock` name; `[1]`: the old blob). The flags are a function of the pair
/// and the hunks, so a path that holds the pair again gets them without a read.
struct Rebuilt {
    hunks: Vec<LineHunk>,
    flags: Vec<Vec<Flag>>,
    lock_new_source: [Option<bool>; 2],
}

/// What the verifier has worked out for a blob pair in this run (#22). Paths
/// that hold the same two blobs are common (a copy, a vendored file), and each
/// would be read and rebuilt again. Every entry is the verifier's own result
/// from the repository, never a value of the model: a path is skipped only for
/// the very pair and the very hunks that were verified before, and a model that
/// names other hunks or another blob is checked in full. The cache holds no
/// blob bytes, so its size is at most one entry per file.
#[derive(Default)]
struct Cache {
    /// Pairs whose line hunks were validated and rebuild the text both ways,
    /// with those hunks and the flags their lines give.
    rebuilt: BTreeMap<PairKey, Rebuilt>,
    /// Pairs with no line hunks: whether the bytes alone excuse it (equal,
    /// binary or an LFS pointer), as opposed to changed text.
    excused: BTreeMap<PairKey, bool>,
    /// The lockfile flag of a blob renamed exactly into a `Cargo.lock` name from
    /// another name, by blob id (R50).
    empty_baseline: BTreeMap<String, bool>,
    /// The bytes parsed for those answers, in file order, against the cap (the
    /// engine's own count, so honest models agree).
    lock_budget: LockBaselineBudget,
}

/// Step 3. The hunks are in file order and every file has hunks (step 1), so a
/// file's hunks are one run.
///
/// The hunk cap is spent at the first file whose line hunks would pass it. From
/// then on the engine diffs nothing: every later changed text file has no line
/// hunks and the reason `hunk_cap_exceeded` (before it looks at the diff
/// budget). So once a file claims that reason, a later file with line hunks is
/// `hunk_after_cap`, and a later zero-line file that is changed text without
/// that reason is `cap_missing`. The first capped file is the first claim in
/// file order: the one that spends the cap cannot be found without a diff, and
/// the recompute checks it.
fn check_files(
    repo: &Repo,
    model: &Model,
    opts: &Options,
    modes: &Sides,
    lock_cap: u64,
) -> Result<Vec<Vec<Flag>>, Error> {
    let claims = Claims {
        hunk_cap: claimed(model, |r| r == Reason::HunkCapExceeded),
        diff_budget: claimed(model, |r| r == Reason::DiffBudgetExceeded),
        diff_work: claimed(model, |r| r == Reason::DiffWorkExceeded),
    };
    // An earlier file claims the hunk cap, or, if it is not spent, the diff
    // budget, or, if neither is, the line bound. The engine can spend only one
    // of them: once one is spent nothing is diffed, so the others cannot be.
    // The order of the three is the engine's: the cap, then the budget, then
    // the line bound (`analyze`, R36).
    let mut cap_spent = false;
    let mut budget_spent = false;
    let mut work_spent = false;
    let mut cache = Cache {
        lock_budget: LockBaselineBudget::new(lock_cap),
        ..Cache::default()
    };
    // The flags the lines and the lockfile of each model hunk give, in hunk
    // order. Zero-line hunks give none.
    let mut content: Vec<Vec<Flag>> = Vec::with_capacity(model.hunks.len());
    let mut start = 0;
    while let Some(first) = model.hunks.get(start) {
        let file = first.file;
        let run = model.hunks[start..]
            .iter()
            .take_while(|h| h.file == file)
            .count();
        let group = &model.hunks[start..start + run];
        start += run;
        let f = model
            .files
            .get(file)
            .ok_or_else(|| fail("hunk_file_range", format!("file {file}")))?;
        check_sides(f, file, modes)?;
        // A file with no line hunks has its one zero-line hunk (step 1) and
        // nothing to rebuild, but it must really have no line changes.
        if group.iter().all(is_zero) {
            let spent = Spent {
                cap: cap_spent,
                budget: budget_spent,
                work: work_spent,
            };
            check_no_line_changes(repo, f, file, opts, &claims, spent, &mut cache)?;
            // The lockfile flag of a pair that was not compared comes from the
            // path and the ids alone (R50). Every other content flag needs
            // lines.
            let (old_path, new_path) = file_paths(f, file)?;
            let into_lock = exact_into_lock(
                old_path.as_deref(),
                new_path.as_deref(),
                &f.old_oid,
                &f.new_oid,
            );
            let flags = if lock_not_compared(new_path.as_deref(), &f.old_oid, &f.new_oid)
                || (into_lock && empty_baseline(repo, f, file, opts, &mut cache))
            {
                vec![Flag::LockfileNewSource]
            } else {
                Vec::new()
            };
            content.extend(std::iter::repeat_n(flags, run));
        } else {
            if cap_spent {
                return Err(fail("hunk_after_cap", format!("file {file}")));
            }
            if budget_spent {
                return Err(fail("hunk_after_budget", format!("file {file}")));
            }
            if work_spent {
                return Err(fail("hunk_after_work", format!("file {file}")));
            }
            content.extend(check_file(repo, f, group, file, opts, &mut cache)?);
        }
        if !cap_spent && !budget_spent && !work_spent {
            cap_spent = claims.hunk_cap(file);
        }
        if !cap_spent && !budget_spent && !work_spent {
            budget_spent = claims.diff_budget(file);
        }
        if !cap_spent && !budget_spent && !work_spent {
            work_spent = claims.diff_work(file);
        }
    }
    Ok(content)
}

/// The files (by index) that `not_analyzed` lists with a reason that `pick`
/// accepts. One slot per file of the model. An index out of range is skipped:
/// `check_not_analyzed` has already rejected it.
fn claimed(model: &Model, pick: impl Fn(Reason) -> bool) -> Vec<bool> {
    let mut claimed = vec![false; model.files.len()];
    for n in model.not_analyzed.iter().filter(|n| pick(n.reason)) {
        if let Some(slot) = claimed.get_mut(n.file) {
            *slot = true;
        }
    }
    claimed
}

/// The path a file is named by in `not_analyzed`: the escaped text of the new
/// path, else the old one.
fn shown_path(f: &ModelFile, file: usize) -> Result<String, Error> {
    let (old_path, new_path) = file_paths(f, file)?;
    Ok(crate::escape_text(
        &new_path.or(old_path).unwrap_or_default(),
    ))
}

/// The modes and the objects of a file must be the ones the tree holds, as the
/// plain two-tree diff lists them for the file's own paths: the old side at the
/// old path, the new side at the new path (`mode_mismatch`, `oid_mismatch`).
/// Nothing else ties them to the tree before the recompute. For a file with no
/// line hunks they are not read at all, and a tree oid on a side would pass as a
/// lie of the tree (`bad_object`), the same blob on both sides as equal bytes.
fn check_sides(f: &ModelFile, file: usize, sides: &Sides) -> Result<(), Error> {
    let (old_path, new_path) = file_paths(f, file)?;
    let in_tree = |path: &RawPath, old_side: bool| {
        let (old, new) = path.as_ref().and_then(|p| sides.get(p))?;
        if old_side { *old } else { *new }
    };
    // A mode that does not parse is not one the tree holds.
    let mode_of = |mode: &Option<String>| match mode {
        None => Ok(None),
        Some(text) => u16::from_str_radix(text, 8)
            .map(Some)
            .map_err(|_| fail("mode_mismatch", format!("file {file}"))),
    };
    let (old, new) = (in_tree(&old_path, true), in_tree(&new_path, false));
    if mode_of(&f.old_mode)? != old.map(|(mode, _)| mode)
        || mode_of(&f.new_mode)? != new.map(|(mode, _)| mode)
    {
        return Err(fail("mode_mismatch", format!("file {file}")));
    }
    // Compared as text: the model's id need not parse for this to fail.
    let id_of = |side: Option<(u16, gix::ObjectId)>| side.map(|(_, id)| id.to_string());
    if f.old_oid != id_of(old) || f.new_oid != id_of(new) {
        return Err(fail("oid_mismatch", format!("file {file}")));
    }
    Ok(())
}

/// A file whose one hunk has no lines must not hide a change. It passes if the
/// two sides hold the same bytes (a pure rename, a mode change, an added empty
/// file), or if the engine would not have line-diffed it: a symlink or a
/// submodule, an entry that lies about its object (`bad_object`, R34), a blob
/// over `max_blob_bytes`, a binary file or an LFS pointer.
/// Each of those is derived here from the modes and the blobs, with the
/// engine's own rules and order, and not taken from `not_analyzed`. The one
/// reasons that cannot be derived are `hunk_cap_exceeded`,
/// `diff_budget_exceeded` and `diff_work_exceeded`, which are read from the model and checked by the
/// recompute.
/// Which of the three bounds an earlier file in the model has claimed.
#[derive(Clone, Copy)]
struct Spent {
    cap: bool,
    budget: bool,
    work: bool,
}

fn check_no_line_changes(
    repo: &Repo,
    f: &ModelFile,
    file: usize,
    opts: &Options,
    claims: &Claims,
    spent: Spent,
    cache: &mut Cache,
) -> Result<(), Error> {
    // An entry that lies about its object (R34) has nothing to read. It is
    // found here from the repository, and not from the model's `not_analyzed`.
    // It comes before the special files, as in the engine: the type bits make
    // 040755 a directory, and only the type bits.
    if side_lies(repo, &f.old_mode, &f.old_oid, file)?
        || side_lies(repo, &f.new_mode, &f.new_oid, file)?
    {
        return Ok(());
    }
    if is_special(f) {
        return Ok(());
    }
    let (old_size, new_size) = (
        side_size(repo, &f.old_oid, file)?,
        side_size(repo, &f.new_oid, file)?,
    );
    if [old_size, new_size]
        .into_iter()
        .flatten()
        .any(|(_, size)| size > opts.max_blob_bytes)
    {
        return Ok(());
    }
    let key = (old_size.map(|(id, _)| id), new_size.map(|(id, _)| id));
    let excused = match cache.excused.get(&key) {
        Some(excused) => *excused,
        None => {
            let old = read_side(repo, &f.old_oid, opts, file)?;
            let new = read_side(repo, &f.new_oid, opts, file)?;
            let excused = old == new
                || is_binary(&old)
                || is_binary(&new)
                || is_lfs_pointer(&old)
                || is_lfs_pointer(&new);
            cache.excused.insert(key, excused);
            excused
        }
    };
    if excused {
        return Ok(());
    }
    // Text that differs, with no line hunk: only a spent hunk cap, diff budget
    // or line bound allows it. After one is spent it must be that one, as the
    // engine gives it.
    let capped = claims.hunk_cap(file);
    let budgeted = claims.diff_budget(file);
    let worked = claims.diff_work(file);
    let (excused, code) = if spent.cap {
        (capped, "cap_missing")
    } else if spent.budget {
        (budgeted, "budget_missing")
    } else if spent.work {
        (worked, "work_missing")
    } else {
        (capped || budgeted || worked, "zero_line_changed")
    };
    if excused {
        return Ok(());
    }
    Err(fail(code, format!("file {file}")))
}

fn check_file(
    repo: &Repo,
    f: &ModelFile,
    group: &[ModelHunk],
    file: usize,
    opts: &Options,
    cache: &mut Cache,
) -> Result<Vec<Vec<Flag>>, Error> {
    if is_special(f) {
        return Err(fail("special_file", format!("file {file}")));
    }
    let hunks: Vec<LineHunk> = group
        .iter()
        .map(|h| LineHunk {
            old_start: h.old_start,
            old_len: h.old_len,
            new_start: h.new_start,
            new_len: h.new_len,
        })
        .collect();
    let key = (
        parse_oid(repo, &f.old_oid, file)?,
        parse_oid(repo, &f.new_oid, file)?,
    );
    let (old_path, new_path) = file_paths(f, file)?;
    let is_lock = new_path.as_deref().is_some_and(is_cargo_lock);
    // The baseline is the old blob only for a case-only rename in place (R53).
    let old_is_lock = baseline_is_old(old_path.as_deref(), new_path.as_deref());
    let slot = usize::from(old_is_lock);
    // The same blobs with the same hunks were rebuilt before. A path named
    // `Cargo.lock` needs the lockfile answer too, and reads again if the entry
    // was made by a path with another name.
    if let Some(done) = cache.rebuilt.get(&key)
        && done.hunks == hunks
        && (!is_lock || done.lock_new_source[slot].is_some())
    {
        return Ok(with_lock(
            done.flags.clone(),
            done.lock_new_source[slot].filter(|_| is_lock),
        ));
    }
    let old = read_side(repo, &f.old_oid, opts, file)?;
    let new = read_side(repo, &f.new_oid, opts, file)?;
    validate_hunks(lines(&old).count(), lines(&new).count(), &hunks)
        .map_err(|e| fail(e.problem.code(), format!("file {file}, hunk {}", e.index)))?;
    // The hunks are valid: the output is the unchanged lines plus the lines the
    // hunks name, so it is no longer than `old` and `new` together.
    if apply(&old, &new, &hunks) != new {
        return Err(fail("reconstruct", format!("file {file}")));
    }
    // The way back. The check is symmetric, so the swapped hunks are valid too.
    // This is belt and braces (#27). With hunks that passed `validate_hunks`
    // (the same number of unchanged lines between hunks on both sides), the
    // forward pass above already makes the unchanged lines of `new` equal
    // those of `old`, so the inverse cannot fail alone. It stays because it is
    // cheap, and because it does not depend on that argument holding.
    let back: Vec<LineHunk> = hunks
        .iter()
        .map(|h| LineHunk {
            old_start: h.new_start,
            old_len: h.new_len,
            new_start: h.old_start,
            new_len: h.old_len,
        })
        .collect();
    if apply(&new, &old, &back) != old {
        return Err(fail("reconstruct", format!("file {file}, inverse")));
    }
    let flags = hunk_content_flags(&new, &hunks);
    let lock = is_lock.then(|| {
        lock_new_source(
            lock_baseline(old_path.as_deref(), new_path.as_deref(), &old),
            &new,
        )
    });
    // Keep the answer of the other baseline, if a path with the other old name
    // made the entry before.
    let mut answers = cache
        .rebuilt
        .get(&key)
        .filter(|done| done.hunks == hunks)
        .map_or([None, None], |done| done.lock_new_source);
    answers[slot] = lock;
    cache.rebuilt.insert(
        key,
        Rebuilt {
            hunks,
            flags: flags.clone(),
            lock_new_source: answers,
        },
    );
    Ok(with_lock(flags, lock))
}

/// The lockfile flag of a blob renamed exactly into a `Cargo.lock` name (R50),
/// from the blob. A blob that is not read counts as unprovable and flags: over
/// the blob cap, a symlink, a gitlink, or an entry the repository cannot read as
/// a blob. Binary text, an LFS pointer and non-UTF-8 text do not parse, so they
/// flag too, as the engine's skip reasons do. Cached by blob id.
fn empty_baseline(
    repo: &Repo,
    f: &ModelFile,
    file: usize,
    opts: &Options,
    cache: &mut Cache,
) -> bool {
    // A symlink or a gitlink is never read, whatever blob its id names, so it is
    // unprovable and neither reads nor touches the cache: a regular file with the
    // same id must get its own answer (the engine's answer for it is separate too).
    if is_special(f) {
        return true;
    }
    let key = f.new_oid.clone().unwrap_or_default();
    if let Some(&done) = cache.empty_baseline.get(&key) {
        return done;
    }
    // A blob that would pass the budget is not read (the engine's rule).
    let flag = match side_size(repo, &f.new_oid, file) {
        Ok(Some((_, size))) if cache.lock_budget.fits(size) => {
            let bytes = read_side(repo, &f.new_oid, opts, file).ok();
            empty_baseline_flag(&mut cache.lock_budget, bytes.as_deref())
        }
        _ => true,
    };
    cache.empty_baseline.insert(key, flag);
    flag
}

/// `flags` with `lockfile_new_source` added to every hunk if the lockfile has a
/// source the old one lacks.
fn with_lock(mut flags: Vec<Vec<Flag>>, lock: Option<bool>) -> Vec<Vec<Flag>> {
    if lock == Some(true) {
        for hunk in &mut flags {
            hunk.push(Flag::LockfileNewSource);
        }
    }
    flags
}

/// Step 5: the model rebuilt from the recorded revisions equals this one.
fn recompute(repo_path: &Path, model: &Model, opts: &Options) -> Result<(), Error> {
    // The rules commit is the one recorded, and only an explicit one is passed:
    // without `--rules` the rules come from `base` (R6).
    let rules = model
        .rules
        .explicit
        .then(|| model.rules.oids.first().map(String::as_str))
        .flatten();
    let rebuilt = build_model(
        repo_path,
        &model.revisions.base,
        &model.revisions.head,
        rules,
        opts,
    )?;
    if &rebuilt == model {
        return Ok(());
    }
    Err(fail("recompute", first_difference(&rebuilt, model)))
}

/// The first top-level part of the model that differs.
fn first_difference(a: &Model, b: &Model) -> &'static str {
    if a.schema_version != b.schema_version {
        "schema_version"
    } else if a.analyzer_version != b.analyzer_version {
        "analyzer_version"
    } else if a.revisions != b.revisions {
        "revisions"
    } else if a.rules != b.rules {
        "rules"
    } else if a.config != b.config {
        "config"
    } else if a.files != b.files {
        "files"
    } else if a.hunks != b.hunks {
        "hunks"
    } else if a.nodes != b.nodes {
        "nodes"
    } else if a.edges != b.edges {
        "edges"
    } else if a.graph != b.graph {
        "graph"
    } else if a.cohorts != b.cohorts {
        // Last of the parts that are built from others: the cohorts are the
        // joins and the order of the edges and the nodes, so a forged edge is
        // named before the cohorts that it would also change.
        "cohorts"
    } else {
        "not_analyzed"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_model;
    use crate::model::ModelHunk;
    use review_testkit::RepoBuilder;

    fn big_file_repo() -> (RepoBuilder, String, String) {
        let mut repo = RepoBuilder::new();
        let text = |edit: Option<usize>| -> Vec<u8> {
            (0..3000)
                .map(|i| match edit {
                    Some(e) if e == i => format!("EDITED {i}\n"),
                    _ => format!("line {i}\n"),
                })
                .collect::<String>()
                .into_bytes()
        };
        repo.write("big.txt", &text(None));
        let base = repo.commit("base");
        repo.write("big.txt", &text(Some(1500)));
        let head = repo.commit("head");
        (repo, base, head)
    }

    fn calls() -> usize {
        APPLY_CALLS.with(std::cell::Cell::get)
    }

    #[test]
    fn a_valid_model_reconstructs_both_ways() {
        let (repo, base, head) = big_file_repo();
        let opts = Options::default();
        let model = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        APPLY_CALLS.with(|c| c.set(0));
        check_conservation(repo.path(), &model, &opts).unwrap();
        // The seam is live: forward and inverse, once for the one text file.
        assert_eq!(calls(), 2);
    }

    #[test]
    fn tampered_hunks_never_reach_apply_hunks() {
        let (repo, base, head) = big_file_repo();
        let opts = Options::default();
        let model = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let original = model.hunks[0].clone();
        let tampered: Vec<(&str, Vec<ModelHunk>)> = vec![
            (
                "repeated",
                (0..1000)
                    .map(|i| ModelHunk {
                        id: format!("{i:064x}"),
                        ..original.clone()
                    })
                    .collect(),
            ),
            (
                "inflated",
                vec![ModelHunk {
                    new_len: 10_000_000,
                    ..original.clone()
                }],
            ),
            (
                "extreme",
                vec![ModelHunk {
                    old_start: usize::MAX,
                    old_len: usize::MAX,
                    new_start: usize::MAX,
                    new_len: usize::MAX,
                    ..original.clone()
                }],
            ),
        ];
        for (name, hunks) in tampered {
            let mut m = model.clone();
            m.hunks = hunks;
            APPLY_CALLS.with(|c| c.set(0));
            let result = check_conservation(repo.path(), &m, &opts);
            assert!(
                matches!(&result, Err(Error::Conservation(_))),
                "{name}: {result:?}"
            );
            assert_eq!(calls(), 0, "{name}: apply_hunks ran on tampered hunks");
        }
    }

    // ---- #4: checks that do not lean on the recompute ----
    //
    // Each tampered model below is one the recompute would refuse (it differs
    // from what the engine builds). The tests call `independent_checks`, which
    // stops before the recompute, so that each shows its own check at work: with
    // the check removed the tampered model passes.

    fn independent(repo: &RepoBuilder, model: &crate::Model, opts: &Options) -> Result<(), Error> {
        independent_checks(&Repo::open(repo.path()).unwrap(), model, opts)
    }

    /// R35: the verifier counts the tree diff itself, with its own walk, and
    /// refuses a change over the limit before it compares the paths with the
    /// model. The recompute is not reached: `independent_checks` stops first.
    #[test]
    fn the_independent_path_check_refuses_a_change_over_the_file_limit() {
        let (repo, base, head) = capped_repo();
        let model = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
        let few = Options {
            max_changed_files: 2,
            ..Options::default()
        };
        match independent(&repo, &model, &few) {
            Err(Error::Usage(m)) => assert!(m.contains("limit of 2 changed entries"), "{m}"),
            other => panic!("expected a usage error, got {other:?}"),
        }
        let exact = Options {
            max_changed_files: 3,
            ..Options::default()
        };
        independent(&repo, &model, &exact).expect("at the limit");
    }

    fn code_of(result: Result<(), Error>) -> String {
        match result {
            Err(Error::Conservation(message)) => message.split(' ').next().unwrap().to_owned(),
            other => panic!("expected a conservation failure, got {other:?}"),
        }
    }

    /// Three files of 30 lines, each edited at the given lines (one hunk per
    /// edit, as the edits are far apart). With `max_hunks` 3 the model has
    /// `a.txt` with its two hunks, and `b.txt` and `c.txt` capped: `a` and `b`
    /// would need four hunks, so `b` is the first capped file.
    fn capped_repo() -> (RepoBuilder, String, String) {
        let text = |tag: &str, edits: &[usize]| -> Vec<u8> {
            (0..30)
                .map(|i| {
                    if edits.contains(&i) {
                        format!("{tag} EDITED {i}\n")
                    } else {
                        format!("{tag} line {i}\n")
                    }
                })
                .collect::<String>()
                .into_bytes()
        };
        let mut repo = RepoBuilder::new();
        for (name, tag) in [("a.txt", "a"), ("b.txt", "b"), ("c.txt", "c")] {
            repo.write(name, &text(tag, &[]));
        }
        let base = repo.commit("base");
        repo.write("a.txt", &text("a", &[5, 20]));
        repo.write("b.txt", &text("b", &[5, 20]));
        repo.write("c.txt", &text("c", &[5]));
        let head = repo.commit("head");
        (repo, base, head)
    }

    fn with_cap(max_hunks: usize) -> Options {
        Options {
            max_hunks,
            ..Options::default()
        }
    }

    #[test]
    fn an_honest_capped_model_passes_the_independent_checks() {
        let (repo, base, head) = capped_repo();
        let opts = with_cap(3);
        let model = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let claimed: Vec<&str> = model.not_analyzed.iter().map(|n| n.path.as_str()).collect();
        assert_eq!(claimed, ["b.txt", "c.txt"]);
        independent(&repo, &model, &opts).expect("an honest model passes");
    }

    /// `c.txt` has its line hunks back although `b.txt` before it is capped.
    /// The totals stay within the cap (2 + 1), the hunks are valid, and they
    /// rebuild the text, so only the order of the cap says it is wrong.
    #[test]
    fn a_file_with_line_hunks_after_the_first_capped_file_is_caught() {
        let (repo, base, head) = capped_repo();
        let opts = with_cap(3);
        let capped = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let full = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
        let mut m = capped.clone();
        m.hunks.retain(|h| h.file != 2);
        m.hunks
            .extend(full.hunks.iter().filter(|h| h.file == 2).cloned());
        m.not_analyzed.retain(|n| n.path != "c.txt");
        assert_eq!(code_of(independent(&repo, &m, &opts)), "hunk_after_cap");
    }

    /// `c.txt` is changed text with no line hunks after a capped file, and
    /// claims the diff budget in place of the cap. That reason excuses a zero-line
    /// changed file by itself, but once the cap is spent the engine gives every
    /// later changed text file the cap first.
    #[test]
    fn a_later_changed_text_file_must_be_capped_too() {
        let (repo, base, head) = capped_repo();
        let opts = with_cap(3);
        let mut m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        for n in &mut m.not_analyzed {
            if n.path == "c.txt" {
                n.reason = crate::model::Reason::DiffBudgetExceeded;
            }
        }
        assert_eq!(code_of(independent(&repo, &m, &opts)), "cap_missing");
    }

    /// A claim belongs to the file the entry names by index (#50), not to the
    /// file whose escaped path equals the entry's text. The entry for `c.txt`
    /// (file 2) carries a wrong path text. `not_analyzed_path` rejects it on its
    /// own (`check_not_analyzed`); `check_files` must still give the claim to
    /// file 2, as the join does not rest on the text.
    #[test]
    fn a_claim_is_joined_to_its_file_by_index_and_not_by_path_text() {
        let (repo, base, head) = capped_repo();
        let opts = with_cap(3);
        let mut m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let entry = m.not_analyzed.iter_mut().find(|n| n.file == 2).unwrap();
        entry.path = "elsewhere.txt".into();
        let open = Repo::open(repo.path()).unwrap();
        assert_eq!(
            code_of(independent(&repo, &m, &opts)),
            "not_analyzed_path",
            "the text is checked on its own"
        );
        let modes = check_paths(&open, &m, &opts).unwrap();
        check_files(&open, &m, &opts, &modes, MAX_LOCK_BASELINE_BYTES)
            .expect("file 2 claims the cap by its index");
    }

    /// The three files of `capped_repo` with a diff budget that `a.txt` fits and
    /// `b.txt` would pass: `b.txt` is the first file that claims
    /// `diff_budget_exceeded`, and `c.txt` after it claims it too.
    fn budget_options() -> Options {
        Options {
            max_total_diff_bytes: 700,
            ..Options::default()
        }
    }

    #[test]
    fn an_honest_model_that_spent_the_diff_budget_passes_the_independent_checks() {
        let (repo, base, head) = capped_repo();
        let opts = budget_options();
        let model = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let claimed: Vec<(&str, crate::model::Reason)> = model
            .not_analyzed
            .iter()
            .map(|n| (n.path.as_str(), n.reason))
            .collect();
        assert_eq!(
            claimed,
            [
                ("b.txt", crate::model::Reason::DiffBudgetExceeded),
                ("c.txt", crate::model::Reason::DiffBudgetExceeded)
            ]
        );
        independent(&repo, &model, &opts).expect("an honest model passes");
    }

    /// `c.txt` has its line hunks back although `b.txt` before it claims the
    /// budget. The hunks are valid and rebuild the text, so only the order of
    /// the budget says it is wrong (F5).
    #[test]
    fn a_file_with_line_hunks_after_the_first_budget_claim_is_caught() {
        let (repo, base, head) = capped_repo();
        let opts = budget_options();
        let spent = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let full = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
        let mut m = spent.clone();
        m.hunks.retain(|h| h.file != 2);
        m.hunks
            .extend(full.hunks.iter().filter(|h| h.file == 2).cloned());
        m.not_analyzed.retain(|n| n.path != "c.txt");
        assert_eq!(code_of(independent(&repo, &m, &opts)), "hunk_after_budget");
    }

    /// `c.txt` is changed text with no line hunks after the file that spent the
    /// budget, and claims nothing, or claims the hunk cap. The engine gives
    /// every later changed text file the budget (the cap cannot be spent once the
    /// budget is: no pair is diffed any more).
    #[test]
    fn a_later_changed_text_file_must_claim_the_budget() {
        let (repo, base, head) = capped_repo();
        let opts = budget_options();
        let honest = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let mut none = honest.clone();
        none.not_analyzed.retain(|n| n.path != "c.txt");
        assert_eq!(code_of(independent(&repo, &none, &opts)), "budget_missing");
        let mut capped = honest.clone();
        for n in &mut capped.not_analyzed {
            if n.path == "c.txt" {
                n.reason = crate::model::Reason::HunkCapExceeded;
            }
        }
        assert_eq!(
            code_of(independent(&repo, &capped, &opts)),
            "budget_missing"
        );
    }

    /// The three files of `capped_repo` with a line bound that `a.txt` fits and
    /// `b.txt` would pass (60 lines a pair): `b.txt` is the first file that
    /// claims `diff_work_exceeded`, and `c.txt` after it claims it too (R36).
    fn work_options() -> Options {
        Options {
            max_total_diff_lines: 100,
            ..Options::default()
        }
    }

    #[test]
    fn an_honest_model_that_spent_the_line_bound_passes_the_independent_checks() {
        let (repo, base, head) = capped_repo();
        let opts = work_options();
        let model = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let claimed: Vec<(&str, crate::model::Reason)> = model
            .not_analyzed
            .iter()
            .map(|n| (n.path.as_str(), n.reason))
            .collect();
        assert_eq!(
            claimed,
            [
                ("b.txt", crate::model::Reason::DiffWorkExceeded),
                ("c.txt", crate::model::Reason::DiffWorkExceeded)
            ]
        );
        independent(&repo, &model, &opts).expect("an honest model passes");
    }

    /// `c.txt` has its line hunks back although `b.txt` before it claims the
    /// line bound. The hunks are valid and rebuild the text, so only the order
    /// of the bound says it is wrong.
    #[test]
    fn a_file_with_line_hunks_after_the_first_work_claim_is_caught() {
        let (repo, base, head) = capped_repo();
        let opts = work_options();
        let spent = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let full = build_model(repo.path(), &base, &head, None, &Options::default()).unwrap();
        let mut m = spent.clone();
        m.hunks.retain(|h| h.file != 2);
        m.hunks
            .extend(full.hunks.iter().filter(|h| h.file == 2).cloned());
        m.not_analyzed.retain(|n| n.path != "c.txt");
        assert_eq!(code_of(independent(&repo, &m, &opts)), "hunk_after_work");
    }

    /// `c.txt` is changed text with no line hunks after the file that spent the
    /// line bound, and claims nothing, the hunk cap or the byte budget. The
    /// engine gives every later changed text file `diff_work_exceeded`: once the
    /// bound is spent nothing is diffed, so no other bound can be spent.
    #[test]
    fn a_later_changed_text_file_must_claim_the_line_bound() {
        use crate::model::Reason;
        let (repo, base, head) = capped_repo();
        let opts = work_options();
        let honest = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let mut none = honest.clone();
        none.not_analyzed.retain(|n| n.path != "c.txt");
        assert_eq!(code_of(independent(&repo, &none, &opts)), "work_missing");
        for other in [Reason::HunkCapExceeded, Reason::DiffBudgetExceeded] {
            let mut m = honest.clone();
            for n in &mut m.not_analyzed {
                if n.path == "c.txt" {
                    n.reason = other;
                }
            }
            assert_eq!(code_of(independent(&repo, &m, &opts)), "work_missing");
        }
    }

    fn tamper_mode(m: &mut crate::Model, path: &str, old: Option<&str>, new: Option<&str>) {
        let f = m
            .files
            .iter_mut()
            .find(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
            .unwrap();
        if let Some(mode) = old {
            f.old_mode = Some(mode.to_owned());
        }
        if let Some(mode) = new {
            f.new_mode = Some(mode.to_owned());
        }
    }

    /// A mode in the model that the tree does not hold, on a zero-line file.
    /// No other check reads these modes: only the fingerprint holds them, and
    /// the recompute is the one place that rebuilds a fingerprint.
    #[test]
    fn the_mode_of_a_zero_line_file_must_be_the_mode_in_the_tree() {
        use review_testkit::{mode_only, rename_pure, symlink_added};
        let opts = Options::default();
        // (scenario, path, old mode to write, new mode to write)
        type Case = (
            review_testkit::Scenario,
            &'static str,
            Option<&'static str>,
            Option<&'static str>,
        );
        let cases: Vec<Case> = vec![
            // A mode change: the new side says it did not change.
            (mode_only(), "mode.sh", None, Some("100644")),
            // A pure rename: the old side.
            (rename_pure(), "renamed_a.txt", Some("100755"), None),
            // A symlink, which is never read: the mode is still the tree's.
            (symlink_added(), "link", None, Some("120777")),
        ];
        for (s, path, old, new) in cases {
            let mut m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
            independent(&s.repo, &m, &opts).expect("the honest model passes");
            tamper_mode(&mut m, path, old, new);
            assert_eq!(
                code_of(independent(&s.repo, &m, &opts)),
                "mode_mismatch",
                "{path}"
            );
        }
    }

    // ---- F3: the parse of an exact-rename baseline is bounded (R53 text) ----

    fn independent_cap(repo: &RepoBuilder, model: &crate::Model, cap: u64) -> Result<(), Error> {
        independent_checks_with_lock_cap(
            &Repo::open(repo.path()).unwrap(),
            model,
            &Options::default(),
            cap,
        )
    }

    fn lock_flags(m: &crate::Model, dir: &str) -> Vec<crate::Flag> {
        let path = format!("{dir}/Cargo.lock");
        let file = m
            .files
            .iter()
            .position(|f| f.new_path.as_deref() == Some(path.as_str()))
            .expect("the file");
        m.hunks
            .iter()
            .find(|h| h.file == file)
            .expect("a hunk")
            .flags
            .clone()
    }

    /// Three distinct 100-byte blobs against a cap of 250. The verifier counts
    /// as the engine does, in file order: it parses two, and the third is
    /// flagged unparsed. The honest model passes at that cap, a model that
    /// clears the flag of the third fails, and at the real cap the same model
    /// is wrong (the third would parse and hold no source).
    #[test]
    fn the_verifier_mirrors_the_parse_cap() {
        let s = review_testkit::exact_lock_renames(&[
            ("a", "one", 100),
            ("b", "two", 100),
            ("c", "three", 100),
        ]);
        let mut m = crate::model::build_model_with_lock_cap(
            s.repo.path(),
            &s.base,
            &s.head,
            None,
            &Options::default(),
            250,
        )
        .unwrap();
        assert_eq!(lock_flags(&m, "c"), [crate::Flag::LockfileNewSource]);
        assert_eq!(lock_flags(&m, "b"), []);
        crate::model::flags::LOCK_PARSES.with(|c| c.set(0));
        independent_cap(&s.repo, &m, 250).expect("the honest model passes");
        assert_eq!(
            crate::model::flags::LOCK_PARSES.with(|c| c.get()),
            2,
            "the verifier parses two blobs, not three"
        );
        assert_eq!(
            code_of(independent_cap(
                &s.repo,
                &m,
                crate::model::flags::MAX_LOCK_BASELINE_BYTES
            )),
            "flags_mismatch",
            "at the real cap the third blob parses and holds no source"
        );
        for h in m.hunks.iter_mut().filter(|h| h.file == 2) {
            h.flags.clear();
        }
        assert_eq!(code_of(independent_cap(&s.repo, &m, 250)), "flags_mismatch");
    }

    /// The verifier charges a binary blob and a pointer as the engine does (read,
    /// not parsed), in file order, and does not read a third blob over the cap.
    #[test]
    fn the_verifier_charges_binary_and_pointer_blobs_and_does_not_read_past_the_cap() {
        use crate::model::flags::{LOCK_PARSES, LOCK_READS};
        let pointer = review_testkit::lock_pointer_blob("ptr");
        let s = review_testkit::exact_renames_into_lock_names(&[
            ("a", review_testkit::lock_binary_blob("bin", 100)),
            ("b", pointer.clone()),
            ("c", review_testkit::lock_comment_blob("txt", 100)),
        ]);
        let cap = 100 + pointer.len() as u64 + 99;
        let m = crate::model::build_model_with_lock_cap(
            s.repo.path(),
            &s.base,
            &s.head,
            None,
            &Options::default(),
            cap,
        )
        .unwrap();
        for dir in ["a", "b", "c"] {
            assert_eq!(
                lock_flags(&m, dir),
                [crate::Flag::LockfileNewSource],
                "{dir}"
            );
        }
        LOCK_READS.with(|c| c.set(0));
        LOCK_PARSES.with(|c| c.set(0));
        independent_cap(&s.repo, &m, cap).expect("the honest model passes");
        assert_eq!(LOCK_READS.with(|c| c.get()), 2, "the third is not read");
        assert_eq!(LOCK_PARSES.with(|c| c.get()), 0, "nothing is parsed");
        // One more byte of cap and the third blob is read and parses clean: the
        // model above is then wrong about it.
        assert_eq!(
            code_of(independent_cap(&s.repo, &m, cap + 1)),
            "flags_mismatch"
        );
    }

    /// A repeated blob is charged once by the verifier too, and the boundary is
    /// the same: a cap equal to the bytes parsed passes.
    #[test]
    fn the_verifier_charges_a_repeated_blob_once_and_fits_the_boundary() {
        let s = review_testkit::exact_lock_renames(&[
            ("a", "same", 100),
            ("b", "same", 100),
            ("c", "other", 100),
        ]);
        let m = crate::model::build_model_with_lock_cap(
            s.repo.path(),
            &s.base,
            &s.head,
            None,
            &Options::default(),
            200,
        )
        .unwrap();
        for dir in ["a", "b", "c"] {
            assert_eq!(lock_flags(&m, dir), [], "{dir}");
        }
        independent_cap(&s.repo, &m, 200).expect("two distinct blobs fit 200");
        assert_eq!(
            code_of(independent_cap(&s.repo, &m, 199)),
            "flags_mismatch",
            "one byte under, the second distinct blob is not parsed"
        );
    }

    // ---- #22: a blob pair is read and rebuilt once ----

    fn reads() -> usize {
        BLOB_READS.with(std::cell::Cell::get)
    }

    fn reset() {
        APPLY_CALLS.with(|c| c.set(0));
        BLOB_READS.with(|c| c.set(0));
    }

    /// 200 paths hold one pair of blobs, with three hunks each. The verifier
    /// reads the pair and rebuilds the text once, forward and back, and not once
    /// per path. Measured before the change (debug build, `lines` = 20,000):
    /// `build_model` 0.87 s, `check_conservation` 4.86 s. After it,
    /// `check_conservation` is little more than the recompute inside it, so a
    /// time limit that fails the old code (5 s) leaves no margin over the new
    /// one (about 1 s) on a slow runner: the test counts the work instead.
    #[test]
    fn paths_that_share_a_blob_pair_are_read_and_rebuilt_once() {
        let s = review_testkit::shared_blob_pair(200, 2000);
        let opts = Options::default();
        let model = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        assert_eq!((model.files.len(), model.hunks.len()), (200, 600));
        reset();
        independent(&s.repo, &model, &opts).expect("an honest model passes");
        assert_eq!(calls(), 2, "apply_hunks: forward and back, once");
        assert_eq!(reads(), 2, "the old and the new blob, once");
    }

    /// The same for files with no line hunks: the hunk cap is spent at the first
    /// file, so all 200 paths are changed text that claims the cap, and the
    /// verifier classifies the pair once.
    #[test]
    fn zero_line_paths_that_share_a_blob_pair_are_read_once() {
        let s = review_testkit::shared_blob_pair(200, 2000);
        let opts = with_cap(1);
        let model = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        assert_eq!((model.files.len(), model.hunks.len()), (200, 200));
        reset();
        independent(&s.repo, &model, &opts).expect("an honest model passes");
        assert_eq!(reads(), 2, "the old and the new blob, once");
    }

    /// Three paths. `p.txt` goes from blob A to blob C. `q.txt` shares the old
    /// blob with it and `r.txt` shares the new one, and each is given the hunk of
    /// `p.txt`, which does not rebuild them. A cache that keyed on only one of
    /// the two ids would take the hunk as verified.
    fn pairs_sharing_one_side() -> (RepoBuilder, String, String) {
        let mut repo = RepoBuilder::new();
        repo.write("p.txt", b"a\nb\nc\n");
        repo.write("q.txt", b"a\nb\nc\n");
        repo.write("r.txt", b"a\nb1\nb2\nc\n");
        let base = repo.commit("base");
        repo.write("p.txt", b"a\nX\nc\n");
        repo.write("q.txt", b"a\nY\nZ\nc\n");
        repo.write("r.txt", b"a\nX\nc\n");
        let head = repo.commit("head");
        (repo, base, head)
    }

    #[test]
    fn a_pair_that_shares_only_one_blob_is_not_taken_as_verified() {
        let (repo, base, head) = pairs_sharing_one_side();
        let opts = Options::default();
        let model = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        independent(&repo, &model, &opts).expect("an honest model passes");
        // p.txt (file 0) has one hunk, (1,1,1,1). The others get its numbers.
        let p_hunk = model.hunks[0].clone();
        assert_eq!((p_hunk.old_len, p_hunk.new_len), (1, 1));
        for (name, file) in [("q.txt", 1), ("r.txt", 2)] {
            let mut m = model.clone();
            for h in m.hunks.iter_mut().filter(|h| h.file == file) {
                (h.old_start, h.old_len, h.new_start, h.new_len) = (
                    p_hunk.old_start,
                    p_hunk.old_len,
                    p_hunk.new_start,
                    p_hunk.new_len,
                );
            }
            // Two ids stay different: the duplicate-id check is not what is tested.
            assert_eq!(
                code_of(independent(&repo, &m, &opts)),
                "hunk_tail",
                "{name}"
            );
        }
    }

    /// The same pair with other hunks is verified on its own, not skipped.
    #[test]
    fn the_same_pair_with_other_hunks_is_verified_again() {
        let s = review_testkit::shared_blob_pair(3, 2000);
        let opts = Options::default();
        let mut model = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        independent(&s.repo, &model, &opts).expect("an honest model passes");
        // The third path (file 2) says its first hunk adds one more line.
        let at = model.hunks.iter().position(|h| h.file == 2).unwrap();
        model.hunks[at].new_len += 1;
        assert!(independent(&s.repo, &model, &opts).is_err());
    }

    /// The pair of a path with no line hunks is classified from its own two
    /// blobs. `p.txt` is a mode change (one blob on both sides, so the bytes
    /// excuse it). `q.txt` is a real text edit that shares the old blob with it
    /// (case one) or the new blob (case two), and is given a zero-line hunk.
    #[test]
    fn a_zero_line_pair_that_shares_one_blob_is_classified_on_its_own() {
        use crate::model::ModelHunk;
        for (name, q_old, q_new) in [
            ("shared new blob", "old text\n", "same\n"),
            ("shared old blob", "same\n", "new text\n"),
        ] {
            let mut repo = RepoBuilder::new();
            repo.write("p.txt", b"same\n");
            repo.write("q.txt", q_old.as_bytes());
            let base = repo.commit("base");
            repo.chmod_x("p.txt");
            repo.write("q.txt", q_new.as_bytes());
            let head = repo.commit("head");
            let opts = Options::default();
            let model = build_model(repo.path(), &base, &head, None, &opts).unwrap();
            independent(&repo, &model, &opts).expect("an honest model passes");
            let mut m = model.clone();
            let template = m.hunks.pop().expect("q.txt is the last file");
            assert_eq!(template.file, 1);
            m.hunks.push(ModelHunk {
                id: "f".repeat(64),
                fingerprint: "e".repeat(64),
                old_start: 0,
                old_len: 0,
                new_start: 0,
                new_len: 0,
                ..template
            });
            assert_eq!(
                code_of(independent(&repo, &m, &opts)),
                "zero_line_changed",
                "{name}"
            );
        }
    }

    /// The independent diff names a directory-type entry with permission bits
    /// that names a blob, with its mode (F1).
    #[test]
    fn changed_sides_names_a_directory_mode_with_permission_bits_that_lies() {
        let s = review_testkit::hostile_dir_modes();
        let repo = Repo::open(s.repo.path()).unwrap();
        let (base, head) = (
            repo.resolve_commit(&s.base).unwrap(),
            repo.resolve_commit(&s.head).unwrap(),
        );
        type Pair = (Option<u16>, Option<u16>);
        let modes: Vec<(Vec<u8>, Pair)> =
            crate::changes::changed_sides(&repo, base, head, &Options::default())
                .unwrap()
                .into_iter()
                .map(|(p, (o, n))| (p, (o.map(|s| s.0), n.map(|s| s.0))))
                .collect();
        let odd = Some(0o040755);
        let expected: Vec<(Vec<u8>, Pair)> = vec![
            (b"odd_add".to_vec(), (None, odd)),
            (b"odd_del".to_vec(), (odd, None)),
            (b"odd_mod".to_vec(), (odd, odd)),
            (b"x.txt".to_vec(), (Some(0o100644), Some(0o100644))),
        ];
        assert_eq!(modes, expected);
    }

    // ---- F4: the oids of a file are the tree's ----

    /// One text file edited, with its line hunks replaced by the one zero-line
    /// hunk of a file with no changes. The two oids are what the test sets.
    fn zero_line_edit(old: Option<&str>, new: Option<&str>) -> Result<(), Error> {
        use crate::model::ModelHunk;
        let mut repo = RepoBuilder::new();
        repo.write("f.txt", b"one\ntwo\n");
        let base = repo.commit("base");
        repo.write("f.txt", b"one\nTWO\n");
        let head = repo.commit("head");
        let opts = Options::default();
        let mut m = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        independent(&repo, &m, &opts).expect("an honest model passes");
        let template = m.hunks.pop().unwrap();
        m.hunks = vec![ModelHunk {
            old_start: 0,
            old_len: 0,
            new_start: 0,
            new_len: 0,
            ..template
        }];
        if let Some(old) = old {
            m.files[0].old_oid = Some(old.to_owned());
        }
        if let Some(new) = new {
            m.files[0].new_oid = Some(new.to_owned());
        }
        independent(&repo, &m, &opts)
    }

    /// A model that names other objects than the tree does, on a file with no
    /// line hunks. Today the oid of such a file is checked by nothing before the
    /// recompute: a tree oid on a side is taken for a lie of the tree (the file
    /// has nothing to read), and the same blob on both sides has equal bytes.
    #[test]
    fn the_oids_of_a_zero_line_file_must_be_the_trees() {
        let mut repo = RepoBuilder::new();
        repo.write("f.txt", b"one\ntwo\n");
        repo.commit("base");
        let root_tree = repo.git(&["rev-parse", "HEAD^{tree}"]).trim().to_owned();
        let old_blob = repo.git(&["rev-parse", "HEAD:f.txt"]).trim().to_owned();
        // A tree oid on the new side.
        assert_eq!(
            code_of(zero_line_edit(None, Some(&root_tree))),
            "oid_mismatch"
        );
        // The same blob on both sides: equal bytes, so nothing reads a change.
        assert_eq!(
            code_of(zero_line_edit(None, Some(&old_blob))),
            "oid_mismatch"
        );
    }

    #[test]
    fn the_oids_of_a_renamed_file_are_checked_per_path() {
        use review_testkit::rename_pure;
        let mut s = rename_pure();
        // Another blob that the repository holds.
        s.repo.write("other.txt", b"another file\n");
        let other = s
            .repo
            .git(&["hash-object", "-w", "other.txt"])
            .trim()
            .to_owned();
        let opts = Options::default();
        let model = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        independent(&s.repo, &model, &opts).expect("an honest model passes");
        // The old and the new side each name the wrong object.
        for side in [true, false] {
            let mut m = model.clone();
            if side {
                m.files[0].old_oid = Some(other.clone());
            } else {
                m.files[0].new_oid = Some(other.clone());
            }
            assert_eq!(
                code_of(independent(&s.repo, &m, &opts)),
                "oid_mismatch",
                "old side: {side}"
            );
        }
        // A side that the file does not have.
        let mut m = model.clone();
        m.files[0].old_oid = None;
        assert_eq!(code_of(independent(&s.repo, &m, &opts)), "oid_mismatch");
    }
    // ---- #17: the file index and the path bytes of `not_analyzed` ----
    //
    // Each tampered entry below is also one the recompute would refuse. The
    // tests stop before it, so that each check shows its own work.

    /// `eq_classes` has a renamed binary (`bin_new.dat`, old path `bin_old.dat`)
    /// and other listed files, so a path that names a file by its new path, and
    /// an old path that must not be used.
    fn listed_scenario() -> (review_testkit::Scenario, crate::Model) {
        let s = review_testkit::eq_classes();
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        (s, m)
    }

    fn entry_of<'a>(m: &'a mut crate::Model, path: &str) -> &'a mut crate::model::NotAnalyzed {
        m.not_analyzed
            .iter_mut()
            .find(|n| n.path == path)
            .unwrap_or_else(|| panic!("no entry for {path}"))
    }

    #[test]
    fn an_honest_not_analyzed_list_passes_the_independent_checks() {
        let (s, m) = listed_scenario();
        assert!(!m.not_analyzed.is_empty());
        independent(&s.repo, &m, &Options::default()).expect("an honest model passes");
    }

    #[test]
    fn a_not_analyzed_file_index_out_of_range_is_caught() {
        let (s, mut m) = listed_scenario();
        for bad in [m.files.len(), usize::MAX] {
            entry_of(&mut m, "bin_new.dat").file = bad;
            assert_eq!(
                code_of(independent(&s.repo, &m, &Options::default())),
                "not_analyzed_file",
                "{bad}"
            );
        }
    }

    #[test]
    fn a_not_analyzed_file_index_of_another_file_is_caught() {
        let (s, mut m) = listed_scenario();
        let other = m
            .files
            .iter()
            .position(|f| f.new_path.as_deref() == Some("mode_bin.dat"))
            .unwrap();
        entry_of(&mut m, "bin_new.dat").file = other;
        assert_eq!(
            code_of(independent(&s.repo, &m, &Options::default())),
            "not_analyzed_path"
        );
    }

    #[test]
    fn a_not_analyzed_path_that_is_not_the_files_is_caught() {
        let (s, mut m) = listed_scenario();
        // The old path of a renamed file does not name it: the new path does.
        entry_of(&mut m, "bin_new.dat").path = "bin_old.dat".into();
        assert_eq!(
            code_of(independent(&s.repo, &m, &Options::default())),
            "not_analyzed_path"
        );
    }

    #[test]
    fn a_not_analyzed_path_hex_that_is_not_the_files_is_caught() {
        let (s, m) = listed_scenario();
        let file = m
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("bin_new.dat"))
            .unwrap();
        let old_hex = file.old_path_bytes_hex.clone().expect("a renamed file");
        let tampers = [
            ("the old path", old_hex),
            ("empty", String::new()),
            (
                "upper case",
                file.new_path_bytes_hex.clone().unwrap().to_uppercase(),
            ),
            ("not hex", "zz".into()),
        ];
        for (name, hex) in tampers {
            let mut m = m.clone();
            entry_of(&mut m, "bin_new.dat").path_bytes_hex = hex;
            assert_eq!(
                code_of(independent(&s.repo, &m, &Options::default())),
                "not_analyzed_hex",
                "{name}"
            );
        }
    }

    // ---- M1.3: the parse reasons hide nothing (R59, ADR 0022) ----

    /// `ok.py` (clean), `bad.py` (a parse error), `main.go` (no grammar) and
    /// `data.json` (config kind), each with line hunks, and the honest model.
    fn parse_scenario() -> (review_testkit::Scenario, crate::Model) {
        let mut repo = RepoBuilder::new();
        let ok = |n: u32| format!("def f(x):\n    return x + {n}\n").into_bytes();
        repo.write("ok.py", &ok(1));
        repo.write("bad.py", b"def a():\n    return 1\n");
        repo.write("main.go", b"package main\n");
        repo.write("data.json", b"{\"a\": 1}\n");
        repo.write("old.go", b"package moved\n");
        let base = repo.commit("base");
        repo.write("ok.py", &ok(2));
        repo.write("bad.py", b"def a(:\n    return 2\n");
        repo.write("main.go", b"package other\n");
        repo.write("data.json", b"{\"a\": 2}\n");
        // An exact rename: a file with no line hunks, and no line changes.
        repo.remove("old.go");
        repo.write("moved.go", b"package moved\n");
        let head = repo.commit("head");
        let s = review_testkit::Scenario { repo, base, head };
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        (s, m)
    }

    fn index_of(m: &crate::Model, path: &str) -> usize {
        m.files
            .iter()
            .position(|f| f.new_path.as_deref() == Some(path))
            .unwrap_or_else(|| panic!("no file {path}"))
    }

    fn claim(m: &mut crate::Model, path: &str, reason: Reason) {
        let file = index_of(m, path);
        let f = &m.files[file];
        let entry = crate::model::NotAnalyzed {
            file,
            path: f.new_path.clone().unwrap(),
            path_bytes_hex: f.new_path_bytes_hex.clone().unwrap(),
            reason,
        };
        m.not_analyzed.push(entry);
        m.not_analyzed.sort_by(|a, b| a.path.cmp(&b.path));
        // A file with a reason has no `test_links` (R83, `graph_test_links`): the
        // engine never gives it one, so a claim that is well formed clears it.
        m.files[file].test_links = None;
    }

    /// The file's line hunks replaced by its one zero-line hunk.
    fn drop_hunks(m: &mut crate::Model, path: &str) {
        let file = index_of(m, path);
        let first = m.hunks.iter().position(|h| h.file == file).unwrap();
        let mut zero = m.hunks[first].clone();
        zero.id = format!("{:x}", 0xabcdef_u32);
        (zero.old_start, zero.old_len, zero.new_start, zero.new_len) = (0, 0, 0, 0);
        let gone: Vec<String> = m
            .hunks
            .iter()
            .filter(|h| h.file == file)
            .map(|h| h.id.clone())
            .collect();
        m.hunks.retain(|h| h.file != file);
        m.hunks.insert(first, zero);
        // The edges of the dropped hunks, and the symbol nodes that only they
        // used, go too (M1.5b): the model then has no graph fault, and the
        // check that is under test is the one that sees the missing hunks.
        m.edges
            .retain(|e| !gone.contains(&e.from) && !gone.contains(&e.to));
        let used: Vec<String> = m
            .edges
            .iter()
            .flat_map(|e| [e.from.clone(), e.to.clone()])
            .collect();
        m.nodes.retain(|n| used.contains(&n.id));
    }

    #[test]
    fn an_honest_model_with_parse_reasons_passes_the_check() {
        let (s, m) = parse_scenario();
        let listed: Vec<_> = m
            .not_analyzed
            .iter()
            .map(|n| (n.path.as_str(), n.reason))
            .collect();
        assert_eq!(
            listed,
            [
                ("bad.py", Reason::ParseError),
                ("main.go", Reason::UnsupportedLanguage)
            ]
        );
        independent(&s.repo, &m, &Options::default()).expect("independent checks");
        check_conservation(s.repo.path(), &m, &Options::default()).expect("check");
    }

    /// R59: a parse reason is a note. A file that lost its line hunks and claims
    /// `parse_error` or `parse_budget_exceeded` is still a changed text file with
    /// no hunks, and the existing check refuses it. The independent checks alone
    /// refuse it: it is not the recompute that does.
    #[test]
    fn a_zero_line_file_cannot_claim_a_parse_reason_to_excuse_missing_hunks() {
        let (s, honest) = parse_scenario();
        for path in ["ok.py", "bad.py"] {
            for reason in [Reason::ParseError, Reason::ParseBudgetExceeded] {
                let mut m = honest.clone();
                drop_hunks(&mut m, path);
                // `bad.py` already lists `parse_error`; a repeat is the same lie.
                m.not_analyzed.retain(|n| n.path != path);
                claim(&mut m, path, reason);
                assert_eq!(
                    code_of(independent(&s.repo, &m, &Options::default())),
                    "zero_line_changed",
                    "{path} {reason:?}"
                );
            }
        }
    }

    /// An `unsupported_language` entry that the path, the kind and the hunks of
    /// the model do not allow is refused by the independent checks, whatever the
    /// recompute would say (the engine's own function decides).
    #[test]
    fn forged_unsupported_language_fails() {
        let (s, honest) = parse_scenario();
        // A `.py` file has a grammar; a `config`-kind file is classified by path.
        for path in ["ok.py", "data.json"] {
            let mut m = honest.clone();
            claim(&mut m, path, Reason::UnsupportedLanguage);
            assert_eq!(
                code_of(independent(&s.repo, &m, &Options::default())),
                "parse_reason_mismatch",
                "{path}"
            );
        }
        // A zero-line file has no line hunks, so no language is unsupported.
        let mut m = honest.clone();
        claim(&mut m, "moved.go", Reason::UnsupportedLanguage);
        assert_eq!(
            code_of(independent(&s.repo, &m, &Options::default())),
            "parse_reason_mismatch",
            "a zero-line file"
        );
    }

    /// `parse_error` and `parse_budget_exceeded` depend on running the parser, so
    /// only the recompute can see a missing or a forged one. They hide nothing
    /// (R59): the independent checks pass, and the recompute refuses.
    #[test]
    fn a_missing_or_forged_parse_error_is_caught_by_the_recompute() {
        let (s, honest) = parse_scenario();
        let opts = Options::default();
        let mut missing = honest.clone();
        missing
            .not_analyzed
            .retain(|n| n.reason != Reason::ParseError);
        let mut forged = honest.clone();
        claim(&mut forged, "ok.py", Reason::ParseError);
        let mut budget = honest.clone();
        claim(&mut budget, "ok.py", Reason::ParseBudgetExceeded);
        for (name, m) in [("missing", missing), ("forged", forged), ("budget", budget)] {
            independent(&s.repo, &m, &opts).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(
                code_of(check_conservation(s.repo.path(), &m, &opts)),
                "recompute",
                "{name}"
            );
        }
    }

    // ---- M1.4: the change kinds (R61, R67, ADR 0023) ----

    /// A repo with one hunk of each case: an eligible Rust file (`src/value.rs`),
    /// a Python file, a Go file and a text file, a governance file (`t0`), a
    /// Rust file with a flagged line, a file whose mode changes with an edit, and
    /// an exact rename (a zero-line hunk). The model is the honest one: every
    /// hunk is `edit` or `renamed`, and `confidence_milli` is absent.
    fn kinds_scenario() -> (review_testkit::Scenario, crate::Model) {
        let mut repo = RepoBuilder::new();
        let rust = |n: u32| format!("fn v() -> u32 {{\n    {n}\n}}\n").into_bytes();
        repo.write("src/value.rs", &rust(1));
        repo.write("src/tool.py", b"def f():\n    return 1\n");
        repo.write("src/main.go", b"package main\n\nvar x = 1\n");
        repo.write("notes.txt", b"one\n");
        repo.write(".github/workflows/ci.yml", b"name: ci\non: push\n");
        repo.write("src/flag.rs", b"fn g() {}\n");
        repo.write("run.sh", b"echo one\n");
        repo.write("old.txt", b"the same text, moved to a new name\n");
        let base = repo.commit("base");
        repo.write("src/value.rs", &rust(2));
        repo.write("src/tool.py", b"def f():\n    return 2\n");
        repo.write("src/main.go", b"package main\n\nvar x = 2\n");
        repo.write("notes.txt", b"two\n");
        repo.write(".github/workflows/ci.yml", b"name: ci\non: pull_request\n");
        repo.write("src/flag.rs", "fn g() {}\n// \u{202e}x\n".as_bytes());
        repo.write("run.sh", b"echo two\n");
        repo.chmod_x("run.sh");
        repo.remove("old.txt");
        repo.write("new.txt", b"the same text, moved to a new name\n");
        let head = repo.commit("head");
        let s = review_testkit::Scenario { repo, base, head };
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        (s, m)
    }

    /// Set the kind of the hunks of `path`. `Mechanical` also gets a confidence,
    /// so that the label is the only thing wrong.
    fn forge(m: &mut crate::Model, path: &str, kind: crate::ChangeKind) {
        let file = index_of(m, path);
        let mut n = 0;
        for h in m.hunks.iter_mut().filter(|h| h.file == file) {
            h.change_kind = kind;
            h.confidence_milli = (kind == crate::ChangeKind::Mechanical).then_some(500);
            n += 1;
        }
        assert!(n > 0, "no hunk for {path}");
    }

    const NEW_KINDS: [crate::ChangeKind; 3] = [
        crate::ChangeKind::Moved,
        crate::ChangeKind::WhitespaceOnly,
        crate::ChangeKind::Mechanical,
    ];

    /// `independent_checks` on a copy of the honest model with `path` forged.
    fn forged(
        s: &review_testkit::Scenario,
        honest: &crate::Model,
        path: &str,
        kind: crate::ChangeKind,
    ) -> Result<(), Error> {
        let mut m = honest.clone();
        forge(&mut m, path, kind);
        independent(&s.repo, &m, &Options::default())
    }

    #[test]
    fn the_kinds_scenario_is_what_the_tests_below_assume() {
        let (s, m) = kinds_scenario();
        independent(&s.repo, &m, &Options::default()).expect("independent checks");
        check_conservation(s.repo.path(), &m, &Options::default()).expect("check");
        let hunk_of = |path: &str| {
            let file = index_of(&m, path);
            m.hunks.iter().find(|h| h.file == file).unwrap()
        };
        assert_eq!(hunk_of("src/value.rs").tier, crate::Tier::T2);
        assert!(hunk_of("src/value.rs").flags.is_empty());
        assert_eq!(hunk_of(".github/workflows/ci.yml").tier, crate::Tier::T0);
        assert_eq!(hunk_of("src/flag.rs").flags, [crate::Flag::Bidi]);
        assert_eq!(hunk_of("run.sh").change_kind, crate::ChangeKind::Edit);
        assert_eq!(
            m.files[index_of(&m, "run.sh")].old_mode.as_deref(),
            Some("100644")
        );
        assert_eq!(
            m.files[index_of(&m, "run.sh")].new_mode.as_deref(),
            Some("100755")
        );
        let renamed = hunk_of("new.txt");
        assert_eq!(renamed.change_kind, crate::ChangeKind::Renamed);
        assert!(is_zero(renamed));
    }

    /// The verifier accepts each of the three kinds on an eligible Rust hunk, so
    /// the failures below come from the check and not from a blanket refusal.
    /// Python takes `moved` and `mechanical`, and a Go or text file only
    /// `mechanical` (R67).
    #[test]
    fn the_verifier_accepts_a_kind_where_the_language_allows_it() {
        use crate::ChangeKind::{Mechanical, Moved, WhitespaceOnly};
        let (s, m) = kinds_scenario();
        let table = [
            ("src/value.rs", [true, true, true]),
            ("src/tool.py", [true, false, true]),
            ("src/main.go", [false, false, true]),
            ("notes.txt", [false, false, true]),
        ];
        for (path, want) in table {
            for (kind, ok) in [Moved, WhitespaceOnly, Mechanical].into_iter().zip(want) {
                let got = forged(&s, &m, path, kind);
                if ok {
                    got.unwrap_or_else(|e| panic!("{path} {kind:?}: {e}"));
                } else {
                    assert_eq!(code_of(got), "change_kind_mismatch", "{path} {kind:?}");
                }
            }
        }
    }

    #[test]
    fn a_forged_label_on_a_t0_hunk_fails_change_kind_mismatch() {
        let (s, m) = kinds_scenario();
        forged(&s, &m, "src/value.rs", crate::ChangeKind::WhitespaceOnly).expect("control");
        for kind in NEW_KINDS {
            assert_eq!(
                code_of(forged(&s, &m, ".github/workflows/ci.yml", kind)),
                "change_kind_mismatch",
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_forged_whitespace_only_on_a_python_hunk_fails() {
        let (s, m) = kinds_scenario();
        forged(&s, &m, "src/value.rs", crate::ChangeKind::WhitespaceOnly).expect("rust is fine");
        assert_eq!(
            code_of(forged(
                &s,
                &m,
                "src/tool.py",
                crate::ChangeKind::WhitespaceOnly
            )),
            "change_kind_mismatch"
        );
    }

    #[test]
    fn a_forged_moved_on_a_go_or_text_file_fails() {
        let (s, m) = kinds_scenario();
        forged(&s, &m, "src/value.rs", crate::ChangeKind::Moved).expect("rust is fine");
        forged(&s, &m, "src/tool.py", crate::ChangeKind::Moved).expect("python is fine");
        for path in ["src/main.go", "notes.txt"] {
            assert_eq!(
                code_of(forged(&s, &m, path, crate::ChangeKind::Moved)),
                "change_kind_mismatch",
                "{path}"
            );
        }
    }

    #[test]
    fn a_forged_label_on_a_flagged_hunk_fails() {
        let (s, m) = kinds_scenario();
        for kind in NEW_KINDS {
            assert_eq!(
                code_of(forged(&s, &m, "src/flag.rs", kind)),
                "change_kind_mismatch",
                "{kind:?}"
            );
        }
        forged(&s, &m, "src/value.rs", crate::ChangeKind::Mechanical).expect("control");
    }

    #[test]
    fn a_forged_label_on_a_mode_change_file_fails() {
        let (s, m) = kinds_scenario();
        for kind in NEW_KINDS {
            assert_eq!(
                code_of(forged(&s, &m, "run.sh", kind)),
                "change_kind_mismatch",
                "{kind:?}"
            );
        }
        forged(&s, &m, "notes.txt", crate::ChangeKind::Mechanical).expect("control");
    }

    #[test]
    fn a_forged_label_on_a_zero_line_hunk_fails() {
        let (s, m) = kinds_scenario();
        forged(&s, &m, "src/value.rs", crate::ChangeKind::Moved).expect("control");
        for kind in NEW_KINDS {
            assert_eq!(
                code_of(forged(&s, &m, "new.txt", kind)),
                "change_kind_mismatch",
                "{kind:?}"
            );
        }
        // `edit` on the exact rename is the old failure, still.
        assert_eq!(
            code_of(forged(&s, &m, "new.txt", crate::ChangeKind::Edit)),
            "change_kind_mismatch"
        );
        // `renamed` on a hunk with lines is the old failure, still.
        assert_eq!(
            code_of(forged(&s, &m, "src/value.rs", crate::ChangeKind::Renamed)),
            "change_kind_mismatch"
        );
    }

    /// A repo for the labels that the engine can never produce (F6 of the M1.4
    /// review): a generated Rust file (`gen/g.rs`, by the config of the base
    /// commit), a lockfile, a Rust file whose new side does not parse
    /// (`src/broken.rs`, so `parse_error` is in `not_analyzed`), and a clean one
    /// (`src/ok.rs`). The model is the honest one.
    fn unproven_scenario() -> (review_testkit::Scenario, crate::Model) {
        let mut repo = RepoBuilder::new();
        let rust = |n: u32| format!("fn v() -> u32 {{\n    {n}\n}}\n").into_bytes();
        repo.write(
            ".review-tool/config.toml",
            b"version = 1\ngenerated = ['gen/**']\n",
        );
        repo.write("gen/g.rs", &rust(1));
        repo.write("src/ok.rs", &rust(1));
        repo.write("src/broken.rs", &rust(1));
        repo.write("Cargo.lock", b"# one\n");
        let base = repo.commit("base");
        repo.write("gen/g.rs", &rust(2));
        repo.write("src/ok.rs", &rust(2));
        repo.write("src/broken.rs", b"fn v() -> u32 {\n    (\n}\n");
        repo.write("Cargo.lock", b"# two\n");
        let head = repo.commit("head");
        let s = review_testkit::Scenario { repo, base, head };
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        (s, m)
    }

    #[test]
    fn the_unproven_scenario_is_what_the_tests_below_assume() {
        use crate::ContentKind;
        let (s, m) = unproven_scenario();
        independent(&s.repo, &m, &Options::default()).expect("independent checks");
        check_conservation(s.repo.path(), &m, &Options::default()).expect("check");
        let hunk_of = |path: &str| {
            let file = index_of(&m, path);
            m.hunks.iter().find(|h| h.file == file).unwrap()
        };
        assert_eq!(hunk_of("gen/g.rs").content_kind, ContentKind::Generated);
        assert_eq!(hunk_of("Cargo.lock").content_kind, ContentKind::Lockfile);
        assert_eq!(hunk_of("src/ok.rs").content_kind, ContentKind::Code);
        let broken = index_of(&m, "src/broken.rs");
        let reasons: Vec<Reason> = m
            .not_analyzed
            .iter()
            .filter(|n| n.file == broken)
            .map(|n| n.reason)
            .collect();
        assert_eq!(reasons, [Reason::ParseError]);
        assert!(m.not_analyzed.iter().all(|n| n.file == broken));
    }

    /// The engine sets no proof on a generated file (R57), so a model that says
    /// `whitespace_only` or `moved` there is forged. `mechanical` is a text
    /// match, and the engine groups any text file.
    #[test]
    fn a_forged_whitespace_only_on_a_generated_hunk_fails() {
        use crate::ChangeKind::{Mechanical, Moved, WhitespaceOnly};
        let (s, m) = unproven_scenario();
        forged(&s, &m, "src/ok.rs", WhitespaceOnly).expect("control: a clean Rust file");
        forged(&s, &m, "src/ok.rs", Moved).expect("control: a clean Rust file");
        forged(&s, &m, "gen/g.rs", Mechanical).expect("control: mechanical is allowed");
        for kind in [WhitespaceOnly, Moved] {
            assert_eq!(
                code_of(forged(&s, &m, "gen/g.rs", kind)),
                "change_kind_mismatch",
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_forged_moved_on_a_lockfile_hunk_fails() {
        use crate::ChangeKind::{Mechanical, Moved, WhitespaceOnly};
        use crate::ContentKind::Lockfile;
        let (s, m) = unproven_scenario();
        forged(&s, &m, "Cargo.lock", Mechanical).expect("control: mechanical is allowed");
        for kind in [WhitespaceOnly, Moved] {
            assert_eq!(
                code_of(forged(&s, &m, "Cargo.lock", kind)),
                "change_kind_mismatch",
                "lockfile {kind:?}"
            );
        }
        // No lockfile name has a grammar, so the line above is refused by the
        // path already. A model that gives a Rust path the lockfile content kind
        // is refused by the label, ahead of `content_kind_mismatch`.
        for kind in [WhitespaceOnly, Moved] {
            let mut forged = m.clone();
            let file = index_of(&forged, "src/ok.rs");
            for h in forged.hunks.iter_mut().filter(|h| h.file == file) {
                h.change_kind = kind;
                h.content_kind = Lockfile;
            }
            assert_eq!(
                code_of(independent(&s.repo, &forged, &Options::default())),
                "change_kind_mismatch",
                "rust path with the lockfile kind {kind:?}"
            );
        }
    }

    /// A file with a note in `not_analyzed` that stops the proofs (here
    /// `parse_error`) takes no `whitespace_only` and no `moved`.
    #[test]
    fn a_forged_label_in_a_not_analyzed_file_fails() {
        use crate::ChangeKind::{Mechanical, Moved, WhitespaceOnly};
        let (s, m) = unproven_scenario();
        forged(&s, &m, "src/ok.rs", WhitespaceOnly).expect("control: a clean Rust file");
        forged(&s, &m, "src/broken.rs", Mechanical).expect("control: mechanical is allowed");
        for kind in [WhitespaceOnly, Moved] {
            assert_eq!(
                code_of(forged(&s, &m, "src/broken.rs", kind)),
                "change_kind_mismatch",
                "{kind:?}"
            );
        }
    }

    /// `rename_limit_exceeded` is a note that the engine proves a label under
    /// (the file is parsed and keeps its proofs), so it must not reject one.
    #[test]
    fn a_rename_limit_note_does_not_reject_a_label() {
        use crate::ChangeKind::{Moved, WhitespaceOnly};
        let (s, m) = unproven_scenario();
        for kind in [WhitespaceOnly, Moved] {
            let mut forged = m.clone();
            claim(&mut forged, "src/ok.rs", Reason::RenameLimitExceeded);
            let file = index_of(&forged, "src/ok.rs");
            for h in forged.hunks.iter_mut().filter(|h| h.file == file) {
                h.change_kind = kind;
            }
            // Only the independent checks run, so the claim itself is not
            // judged here: the check that matters is that no label code fires.
            match independent(&s.repo, &forged, &Options::default()) {
                Ok(()) => {}
                Err(e) => assert_ne!(code_of(Err(e)), "change_kind_mismatch", "{kind:?}"),
            }
        }
    }

    #[test]
    fn confidence_is_present_exactly_on_mechanical_hunks() {
        use crate::ChangeKind::{Edit, Mechanical, Renamed};
        let (s, honest) = kinds_scenario();
        let run = |path: &str, kind, confidence: Option<u16>| {
            let mut m = honest.clone();
            let file = index_of(&m, path);
            for h in m.hunks.iter_mut().filter(|h| h.file == file) {
                h.change_kind = kind;
                h.confidence_milli = confidence;
            }
            independent(&s.repo, &m, &Options::default())
        };
        // The honest cases pass: no number on `edit` and `renamed`, and a number
        // from 0 to 1000 on `mechanical`.
        run("src/value.rs", Edit, None).expect("edit without");
        run("new.txt", Renamed, None).expect("renamed without");
        for c in [0, 1, 500, 1000] {
            run("src/value.rs", Mechanical, Some(c)).unwrap_or_else(|e| panic!("{c}: {e}"));
        }
        // A number on any other kind, and none on `mechanical`.
        for (path, kind) in [("src/value.rs", Edit), ("new.txt", Renamed)] {
            assert_eq!(
                code_of(run(path, kind, Some(500))),
                "confidence_mismatch",
                "{kind:?}"
            );
        }
        for kind in [crate::ChangeKind::Moved, crate::ChangeKind::WhitespaceOnly] {
            assert_eq!(
                code_of(run("src/value.rs", kind, Some(500))),
                "confidence_mismatch",
                "{kind:?}"
            );
            run("src/value.rs", kind, None).unwrap_or_else(|e| panic!("{kind:?}: {e}"));
        }
        assert_eq!(
            code_of(run("src/value.rs", Mechanical, None)),
            "confidence_mismatch",
            "mechanical without"
        );
        // Over 1000, up to the largest value.
        for c in [1001, 2000, u16::MAX] {
            assert_eq!(
                code_of(run("src/value.rs", Mechanical, Some(c))),
                "confidence_mismatch",
                "{c}"
            );
        }
    }

    /// A label on an eligible hunk is a statement about bytes. The independent
    /// checks cannot tell a true one from a false one (R67), so they pass, and the
    /// recompute, which builds the labels itself, refuses.
    #[test]
    fn a_forged_label_on_an_eligible_hunk_is_caught_by_the_recompute() {
        let (s, honest) = kinds_scenario();
        let opts = Options::default();
        check_conservation(s.repo.path(), &honest, &opts).expect("honest model");
        // `src/value.rs` changes `1` to `2`: no label is true for it.
        for kind in NEW_KINDS {
            let mut m = honest.clone();
            forge(&mut m, "src/value.rs", kind);
            independent(&s.repo, &m, &opts).unwrap_or_else(|e| panic!("{kind:?}: {e}"));
            assert_eq!(
                code_of(check_conservation(s.repo.path(), &m, &opts)),
                "recompute",
                "{kind:?}"
            );
        }
    }
}
