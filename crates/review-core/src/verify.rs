//! The verifier for I1: everything shown adds up to the raw diff.
//!
//! `check_conservation` is handed a model that may be tampered or hostile. It
//! never trusts it: it rejects, it never panics, and it allocates and loops only
//! in proportion to data that is already in memory or to the repository. Every
//! failure is an `Error::Conservation` whose message starts with a stable short
//! code, the name of the check that failed (see `check_conservation`).

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use crate::changes::validate;
use crate::linediff::{LineHunk, lines};
use crate::model::{ModelFile, ModelHunk};
use crate::{Error, Model, Options, Repo, apply_hunks, build_model, changed_paths, validate_hunks};

#[cfg(test)]
thread_local! {
    /// How many times `check_conservation` called `apply_hunks` on this thread.
    pub(crate) static APPLY_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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

/// A full object id as the model writes it: lowercase hex of a SHA-1 or
/// SHA-256 id. Nothing else is passed to the revision parser, so a ref name,
/// an option or `HEAD~3` in a model is never resolved.
fn is_oid_hex(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_zero(h: &ModelHunk) -> bool {
    (h.old_start, h.old_len, h.new_start, h.new_len) == (0, 0, 0, 0)
}

/// Lowercase hex to bytes, or `None` if it is not that.
fn unhex(s: &str) -> Option<Vec<u8>> {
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
/// 1. Structure, with no repository access:
///    `rules_oids` (not exactly one rules commit in M0b), `revision_format`
///    (a revision that is not a full lowercase object id), `hunk_count` (more
///    line hunks than `max_hunks`; zero-line hunks are not counted, R27),
///    `hunk_file_range`, `hunk_order` (not sorted by file and start),
///    `hunk_missing` (a file with no hunk), `hunk_zero_mix` (a zero-line hunk
///    next to another hunk of the file, R3), `hunk_duplicate_id`.
/// 2. Tree completeness, with the paths the model names: `path_hex`,
///    `files_unsorted`, `path_duplicate`, and `path_set` (the old and new
///    paths of the file units differ from the paths a plain two-tree diff
///    without rename tracking lists).
/// 3. Per file with line hunks, from the blobs named by the model:
///    `special_file`, `blob_oid`, `blob_unreadable`, `blob_too_large`, the
///    hunk problems of `validate_hunks` (`hunk_empty`, `hunk_range`,
///    `hunk_overlap`, `hunk_shift`, `hunk_tail`), and `reconstruct` (applying
///    the hunks to the old text does not give the new text, or the swapped
///    hunks do not give the old text back). `apply_hunks` runs only on hunks
///    that passed `validate_hunks`.
/// 4. `recompute`: `build_model` over the revisions the model records (not
///    ref names) must give a model equal to this one. This catches everything
///    the checks above cannot see: fingerprints, ids, modes, oids of files
///    without line hunks, `not_analyzed`, the config.
///
/// An invalid `Options` is `Error::Usage`; a repository that cannot be opened,
/// or revisions it does not hold, are the errors `Repo` gives (exit 2, not 1).
pub fn check_conservation(repo_path: &Path, model: &Model, opts: &Options) -> Result<(), Error> {
    validate(opts)?;
    check_structure(model, opts)?;
    let repo = Repo::open(repo_path)?;
    check_paths(&repo, model)?;
    check_files(&repo, model, opts)?;
    recompute(repo_path, model, opts)
}

/// Step 1. Linear in the size of the model, which is in memory already.
fn check_structure(model: &Model, opts: &Options) -> Result<(), Error> {
    if model.rules.oids.len() != 1 {
        return Err(fail("rules_oids", model.rules.oids.len()));
    }
    let mut revisions = vec![
        ("base", &model.revisions.base),
        ("head", &model.revisions.head),
    ];
    if model.rules.explicit {
        revisions.push(("rules", &model.rules.oids[0]));
    }
    for (name, rev) in revisions {
        if !is_oid_hex(rev) {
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

/// Step 2: tree completeness (ADR 0009, b).
fn check_paths(repo: &Repo, model: &Model) -> Result<(), Error> {
    let base = repo.resolve_commit(&model.revisions.base)?;
    let head = repo.resolve_commit(&model.revisions.head)?;
    let merge_base = repo.merge_base(base, head)?;
    let expected = changed_paths(repo, merge_base, head)?;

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
    if named != expected {
        return Err(fail(
            "path_set",
            format!("{} named, {} changed", named.len(), expected.len()),
        ));
    }
    Ok(())
}

/// The bytes of one side of a file: nothing if the side is absent. The blob is
/// read only after its size, from the object header, passed the cap.
fn read_side(
    repo: &Repo,
    oid: &Option<String>,
    opts: &Options,
    file: usize,
) -> Result<Vec<u8>, Error> {
    let Some(hex) = oid else {
        return Ok(Vec::new());
    };
    let id = is_oid_hex(hex)
        .then(|| gix::ObjectId::from_hex(hex.as_bytes()).ok())
        .flatten()
        .ok_or_else(|| fail("blob_oid", format!("file {file}")))?;
    // A missing object, or one that is not a blob, is an `Error::Git` here:
    // the model named it, so the model is what is wrong.
    let size = repo
        .blob_size(id)
        .map_err(|_| fail("blob_unreadable", format!("file {file}")))?;
    if size > opts.max_blob_bytes {
        return Err(fail("blob_too_large", format!("file {file}")));
    }
    repo.read_blob(id)
        .map_err(|_| fail("blob_unreadable", format!("file {file}")))
}

/// Step 3. The hunks are in file order and every file has hunks (step 1), so a
/// file's hunks are one run.
fn check_files(repo: &Repo, model: &Model, opts: &Options) -> Result<(), Error> {
    let mut start = 0;
    while let Some(first) = model.hunks.get(start) {
        let file = first.file;
        let run = model.hunks[start..]
            .iter()
            .take_while(|h| h.file == file)
            .count();
        let group = &model.hunks[start..start + run];
        start += run;
        // A file with no line hunks has nothing to rebuild: its one zero-line
        // hunk (step 1), and the recompute vouches for the rest.
        if group.iter().all(is_zero) {
            continue;
        }
        let f = model
            .files
            .get(file)
            .ok_or_else(|| fail("hunk_file_range", format!("file {file}")))?;
        check_file(repo, f, group, file, opts)?;
    }
    Ok(())
}

fn check_file(
    repo: &Repo,
    f: &ModelFile,
    group: &[ModelHunk],
    file: usize,
    opts: &Options,
) -> Result<(), Error> {
    // These are never analyzed, so they never have line hunks. Their ids are
    // not read: a gitlink's id is not in the object store.
    let special = |mode: &Option<String>| matches!(mode.as_deref(), Some("160000" | "120000"));
    if special(&f.old_mode) || special(&f.new_mode) {
        return Err(fail("special_file", format!("file {file}")));
    }
    let old = read_side(repo, &f.old_oid, opts, file)?;
    let new = read_side(repo, &f.new_oid, opts, file)?;
    let hunks: Vec<LineHunk> = group
        .iter()
        .map(|h| LineHunk {
            old_start: h.old_start,
            old_len: h.old_len,
            new_start: h.new_start,
            new_len: h.new_len,
        })
        .collect();
    validate_hunks(lines(&old).count(), lines(&new).count(), &hunks)
        .map_err(|e| fail(e.problem.code(), format!("file {file}, hunk {}", e.index)))?;
    // The hunks are valid: the output is the unchanged lines plus the lines the
    // hunks name, so it is no longer than `old` and `new` together.
    if apply(&old, &new, &hunks) != new {
        return Err(fail("reconstruct", format!("file {file}")));
    }
    // The way back. The check is symmetric, so the swapped hunks are valid too.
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
    Ok(())
}

/// Step 4: the model rebuilt from the recorded revisions equals this one.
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
}
