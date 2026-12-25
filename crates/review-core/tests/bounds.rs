//! The bounds on one run that refuse or degrade by count: the number of
//! changed files (R35, refuses) and the line-diff work (R36, degrades).
//!
//! Limits are set through `Options`, so no test needs a big repository.

use review_core::{
    Error, Options, Repo, build_model, changed_paths, check_conservation, file_changes,
};
use review_testkit::{RepoBuilder, Scenario, rename_pure};

/// `n` files added in one commit: `n` changed files.
fn n_added(n: usize) -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("keep.txt", b"keep\n");
    let base = repo.commit("base");
    for i in 0..n {
        repo.write(format!("f{i:02}.txt"), format!("file {i}\n").as_bytes());
    }
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

fn limit(max_changed_files: usize) -> Options {
    Options {
        max_changed_files,
        ..Options::default()
    }
}

fn ids(s: &Scenario) -> (Repo, gix::ObjectId, gix::ObjectId) {
    let repo = Repo::open(s.repo.path()).expect("open");
    let (base, head) = (
        repo.resolve_commit(&s.base).expect("base"),
        repo.resolve_commit(&s.head).expect("head"),
    );
    (repo, base, head)
}

/// The refusal: a usage error (exit 2) that gives the limit and a way out, and
/// names no path.
fn assert_refusal(result: Result<impl std::fmt::Debug, Error>, limit: usize) {
    match result {
        Err(Error::Usage(message)) => {
            assert!(
                message.contains(&format!(
                    "more than the limit of {limit} changed entries (files, and directories touched, added or removed)"
                )),
                "{message}"
            );
            assert!(message.contains("use git diff"), "{message}");
            assert!(!message.contains(".txt"), "a path in {message}");
        }
        other => panic!("expected a usage error, got {other:?}"),
    }
}

#[test]
fn a_model_of_more_changed_files_than_the_limit_is_refused() {
    let s = n_added(3);
    assert_refusal(
        build_model(s.repo.path(), &s.base, &s.head, None, &limit(2)),
        2,
    );
}

#[test]
fn a_model_of_exactly_the_limit_is_built() {
    let s = n_added(3);
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &limit(3)).expect("at the limit");
    assert_eq!(m.files.len(), 3);
}

#[test]
fn check_refuses_a_change_over_the_limit_and_passes_at_it() {
    let s = n_added(3);
    let opts = limit(3);
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).expect("model");
    check_conservation(s.repo.path(), &m, &opts).expect("at the limit");
    // The model was honest under the larger limit. Under the smaller one the
    // verifier must refuse before it compares anything with the model.
    assert_refusal(check_conservation(s.repo.path(), &m, &limit(2)), 2);
}

#[test]
fn the_list_of_changed_paths_is_refused_over_the_limit() {
    let s = n_added(3);
    let (repo, base, head) = ids(&s);
    assert_refusal(changed_paths(&repo, base, head, &limit(2)), 2);
    assert_eq!(
        changed_paths(&repo, base, head, &limit(3))
            .expect("at the limit")
            .len(),
        3
    );
}

#[test]
fn the_file_list_is_refused_over_the_limit() {
    let s = n_added(3);
    let (repo, base, head) = ids(&s);
    assert_refusal(file_changes(&repo, base, head, &limit(2)), 2);
}

#[test]
fn the_count_is_of_tree_entries_so_a_rename_counts_twice() {
    // R35: the walk counts what it lists, before renames are paired. One
    // renamed file is a deletion and an addition: two entries, one unit.
    let s = rename_pure();
    let (repo, base, head) = ids(&s);
    assert_eq!(
        file_changes(&repo, base, head, &limit(2)).unwrap().0.len(),
        1
    );
    assert_refusal(file_changes(&repo, base, head, &limit(1)), 1);
    assert_refusal(changed_paths(&repo, base, head, &limit(1)), 1);
}

#[test]
fn a_limit_of_zero_is_a_usage_error() {
    // R35: 0 is not "unlimited" and not "refuse everything": it is invalid, as
    // `rename_limit` and `max_total_diff_bytes` are.
    let s = n_added(1);
    let (repo, base, head) = ids(&s);
    let zero = limit(0);
    let named = |result: Result<_, Error>| match result {
        Err(Error::Usage(m)) => assert!(m.contains("max_changed_files"), "{m}"),
        other => panic!("expected a usage error, got {other:?}"),
    };
    named(build_model(s.repo.path(), &s.base, &s.head, None, &zero).map(|_| ()));
    named(file_changes(&repo, base, head, &zero).map(|_| ()));
    named(changed_paths(&repo, base, head, &zero).map(|_| ()));
}

#[test]
fn directory_entries_that_lie_and_change_are_counted_by_every_walk() {
    // R35: each of these 040755 entries names a blob, and each changes. They
    // are modifications of a directory by a directory in the tree diff, and one
    // file unit each in the model. They count once per unit.
    let s = review_testkit::lying_dir_modifications(6);
    let (repo, base, head) = ids(&s);
    assert_refusal(file_changes(&repo, base, head, &limit(5)), 5);
    assert_refusal(changed_paths(&repo, base, head, &limit(5)), 5);
    assert_refusal(
        build_model(s.repo.path(), &s.base, &s.head, None, &limit(5)),
        5,
    );
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &limit(6)).expect("at the limit");
    assert_eq!(m.files.len(), 6);
    // The units and the count agree: the verifier refuses the same change.
    assert_refusal(check_conservation(s.repo.path(), &m, &limit(5)), 5);
    check_conservation(s.repo.path(), &m, &limit(6)).expect("at the limit");
}

#[test]
fn the_count_is_of_entries_so_a_new_directory_counts_with_its_files() {
    // R35 (wording, F2): `x/a.txt` and `y/b.txt` added in new directories are
    // four entries, two files and two added directories. Added and removed
    // directories count: a hostile head could add millions of empty trees.
    let mut repo = RepoBuilder::new();
    repo.write("keep.txt", b"keep\n");
    let base = repo.commit("base");
    repo.write("x/a.txt", b"a\n");
    repo.write("y/b.txt", b"b\n");
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    assert_refusal(
        build_model(s.repo.path(), &s.base, &s.head, None, &limit(3)),
        3,
    );
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &limit(4)).expect("four entries");
    assert_eq!(m.files.len(), 2);
}

#[test]
fn a_directory_that_holds_a_changed_file_counts_as_an_entry() {
    // R35 (wording, R38): a file changed under three existing directories is
    // four entries, the file and the three directories touched. A walk that
    // left them uncounted would hold a path and a queued tree for each, and
    // many disjoint chains would grow that without a bound.
    let mut repo = RepoBuilder::new();
    repo.write("a/b/c/f.txt", b"one\n");
    let base = repo.commit("base");
    repo.write("a/b/c/f.txt", b"two\n");
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    assert_refusal(
        build_model(s.repo.path(), &s.base, &s.head, None, &limit(3)),
        3,
    );
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &limit(4)).expect("four entries");
    assert_eq!(m.files.len(), 1);
}

#[test]
fn many_disjoint_deep_chains_are_refused_by_the_count_of_trees() {
    // 200 chains of 51 directories and one file each: 10,400 entries, and the
    // refusal comes when the count passes 100, long before the files.
    let s = review_testkit::deep_chains(200, 50);
    let (repo, base, head) = ids(&s);
    assert_refusal(file_changes(&repo, base, head, &limit(100)), 100);
    assert_refusal(changed_paths(&repo, base, head, &limit(100)), 100);
    assert_refusal(
        build_model(s.repo.path(), &s.base, &s.head, None, &limit(100)),
        100,
    );
}

#[test]
fn the_entries_of_disjoint_chains_are_every_directory_and_file() {
    // Two chains of 3 directories under `cNNN`: (1 + 3 + 1) entries each.
    let s = review_testkit::deep_chains(2, 3);
    assert_refusal(
        build_model(s.repo.path(), &s.base, &s.head, None, &limit(9)),
        9,
    );
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &limit(10)).expect("ten entries");
    assert_eq!(m.files.len(), 2);
}

// ---- R38: the bytes of a path ----

fn assert_too_long(result: Result<impl std::fmt::Debug, Error>) {
    match result {
        Err(Error::Usage(message)) => assert_eq!(
            message,
            "a path is longer than 4096 bytes; use git diff for a change this size"
        ),
        other => panic!("expected a usage error, got {other:?}"),
    }
}

#[test]
fn a_path_of_several_long_names_over_4096_bytes_is_refused_by_every_walk() {
    // 14 directories of 300 bytes and `f.txt`: 14 * 301 + 5 = 4219 bytes.
    let s = review_testkit::long_path(14, 300);
    let (repo, base, head) = ids(&s);
    assert_too_long(file_changes(&repo, base, head, &Options::default()));
    assert_too_long(changed_paths(&repo, base, head, &Options::default()));
    assert_too_long(build_model(
        s.repo.path(),
        &s.base,
        &s.head,
        None,
        &Options::default(),
    ));
    // The same shape with 13 directories is 3918 bytes, and passes the walks.
    let ok = review_testkit::long_path(13, 300);
    let m = build_model(
        ok.repo.path(),
        &ok.base,
        &ok.head,
        None,
        &Options::default(),
    )
    .expect("under the limit");
    assert_eq!(m.files.len(), 1);
    check_conservation(ok.repo.path(), &m, &Options::default()).expect("under the limit");
    // The verifier refuses the long one too, whatever model it is handed: here
    // the model of the short one, pointed at the long one's commits.
    let mut forged = m.clone();
    forged.revisions.base = s.base.clone();
    forged.revisions.head = s.head.clone();
    assert_too_long(check_conservation(
        s.repo.path(),
        &forged,
        &Options::default(),
    ));
}

#[test]
fn a_path_of_exactly_4096_bytes_passes_and_one_more_is_refused() {
    // One name of 4090 bytes, a slash and `f.txt`: 4096. One byte more: 4097.
    let at = review_testkit::long_path(1, 4090);
    let m = build_model(
        at.repo.path(),
        &at.base,
        &at.head,
        None,
        &Options::default(),
    )
    .expect("4096 bytes");
    assert_eq!(m.files.len(), 1);
    let over = review_testkit::long_path(1, 4091);
    assert_too_long(build_model(
        over.repo.path(),
        &over.base,
        &over.head,
        None,
        &Options::default(),
    ));
}

// ---- R38: the depth of the tree walk ----

fn depth(max_tree_depth: usize) -> Options {
    Options {
        max_tree_depth,
        ..Options::default()
    }
}

/// The refusal for depth: a usage error (exit 2) that gives the limit and a way
/// out, and names no path.
fn assert_too_deep(result: Result<impl std::fmt::Debug, Error>, limit: usize) {
    match result {
        Err(Error::Usage(message)) => {
            assert_eq!(
                message,
                format!(
                    "a path is nested more than the limit of {limit} directories; use git diff for a change this size"
                )
            );
        }
        other => panic!("expected a usage error, got {other:?}"),
    }
}

#[test]
fn a_path_nested_over_the_depth_limit_is_refused_by_every_walk() {
    // The file is 6 directories down.
    let s = review_testkit::deep_chain(6);
    let (repo, base, head) = ids(&s);
    assert_too_deep(file_changes(&repo, base, head, &depth(5)), 5);
    assert_too_deep(changed_paths(&repo, base, head, &depth(5)), 5);
    assert_too_deep(
        build_model(s.repo.path(), &s.base, &s.head, None, &depth(5)),
        5,
    );
    // Exactly at the limit it is built, and the verifier agrees with both.
    let opts = depth(6);
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).expect("at the limit");
    assert_eq!(m.files.len(), 1);
    check_conservation(s.repo.path(), &m, &opts).expect("at the limit");
    assert_too_deep(check_conservation(s.repo.path(), &m, &depth(5)), 5);
}

#[test]
fn the_default_depth_limit_refuses_a_chain_of_1100_directories() {
    let s = review_testkit::deep_chain(1100);
    assert_too_deep(
        build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()),
        1024,
    );
}

#[test]
fn a_depth_limit_of_zero_is_a_usage_error() {
    let s = n_added(1);
    match build_model(s.repo.path(), &s.base, &s.head, None, &depth(0)) {
        Err(Error::Usage(m)) => assert!(m.contains("max_tree_depth"), "{m}"),
        other => panic!("expected a usage error, got {other:?}"),
    }
}

// ---- R36: the line-diff work bound ----

use review_core::line_count;
use review_core::model::{Model, NotAnalyzed, Reason};
use review_testkit::{eq_classes, with_timeout};
use std::time::Duration;

fn work(max_total_diff_lines: u64) -> Options {
    Options {
        max_total_diff_lines,
        ..Options::default()
    }
}

fn text30(tag: &str, edit: bool) -> Vec<u8> {
    (0..30)
        .map(|i| {
            if edit && i == 15 {
                format!("{tag} EDITED {i}\n")
            } else {
                format!("{tag} line {i}\n")
            }
        })
        .collect::<String>()
        .into_bytes()
}

/// `files` files `f1.txt`... of 30 lines each with one edit: 60 lines of old
/// plus new for each pair, and a pair of its own for each file.
fn edited(files: usize) -> Scenario {
    let mut repo = RepoBuilder::new();
    for i in 1..=files {
        repo.write(format!("f{i}.txt"), &text30(&format!("file{i}"), false));
    }
    let base = repo.commit("base");
    for i in 1..=files {
        repo.write(format!("f{i}.txt"), &text30(&format!("file{i}"), true));
    }
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

fn build(s: &Scenario, opts: &Options) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, opts).expect("model")
}

/// The reasons the model lists, as (path, reason).
fn listed(m: &Model) -> Vec<(&str, Reason)> {
    m.not_analyzed
        .iter()
        .map(|n: &NotAnalyzed| (n.path.as_str(), n.reason))
        .collect()
}

fn has_line_hunks(m: &Model, file: usize) -> bool {
    m.hunks
        .iter()
        .any(|h| h.file == file && h.old_len + h.new_len > 0)
}

#[test]
fn lines_are_counted_by_newline_bytes_and_a_last_line_without_one_counts() {
    let cases: [(&[u8], u64); 8] = [
        (b"", 0),
        (b"\n", 1),
        (b"a", 1),
        (b"a\n", 1),
        (b"a\nb", 2),
        (b"a\nb\n", 2),
        (b"\n\n\n", 3),
        (b"a\r\nb\r\n", 2),
    ];
    for (bytes, lines) in cases {
        assert_eq!(line_count(bytes), lines, "{bytes:?}");
    }
}

#[test]
fn the_files_after_the_pair_that_passes_the_line_bound_degrade() {
    let s = edited(4);
    // 60 lines a pair: one fits in 100, a second would make 120.
    let opts = work(100);
    let m = build(&s, &opts);
    assert_eq!(m.files.len(), 4, "nothing is dropped");
    assert!(has_line_hunks(&m, 0));
    assert_eq!(
        listed(&m),
        [
            ("f2.txt", Reason::DiffWorkExceeded),
            ("f3.txt", Reason::DiffWorkExceeded),
            ("f4.txt", Reason::DiffWorkExceeded),
        ]
    );
    for file in 1..4 {
        let own: Vec<_> = m.hunks.iter().filter(|h| h.file == file).collect();
        assert_eq!(own.len(), 1, "file {file}");
        assert_eq!(own[0].old_len + own[0].new_len, 0, "one zero-line hunk");
    }
    assert!(m.to_json().contains("\"diff_work_exceeded\""));
    check_conservation(s.repo.path(), &m, &opts).expect("a degraded model conserves");
}

#[test]
fn a_pair_that_fits_the_line_bound_exactly_is_diffed() {
    let s = edited(4);
    // Two pairs, 120 lines: the bound is passed by the third, not met by the second.
    let m = build(&s, &work(120));
    assert_eq!(
        listed(&m),
        [
            ("f3.txt", Reason::DiffWorkExceeded),
            ("f4.txt", Reason::DiffWorkExceeded),
        ]
    );
    assert!(has_line_hunks(&m, 0) && has_line_hunks(&m, 1));
}

#[test]
fn a_pair_seen_again_is_charged_once() {
    // Paths a, b and c hold the same pair (60 lines). A bound of 90 covers
    // that one charge and not two. A fourth path with a pair of its own needs
    // a second charge and degrades.
    let mut repo = RepoBuilder::new();
    for p in ["a.txt", "b.txt", "c.txt"] {
        repo.write(p, &text30("same", false));
    }
    repo.write("d.txt", &text30("other", false));
    let base = repo.commit("base");
    for p in ["a.txt", "b.txt", "c.txt"] {
        repo.write(p, &text30("same", true));
    }
    repo.write("d.txt", &text30("other", true));
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let m = build(&s, &work(90));
    assert_eq!(listed(&m), [("d.txt", Reason::DiffWorkExceeded)]);
    assert!([0, 1, 2].iter().all(|f| has_line_hunks(&m, *f)));
}

#[test]
fn equal_blobs_are_not_charged_to_the_line_bound() {
    // No diff runs for a pair of equal blobs, so a bound of 1 line does not
    // degrade it.
    let s = eq_classes();
    let m = build(&s, &work(1));
    assert!(
        m.not_analyzed
            .iter()
            .all(|n| n.reason != Reason::DiffWorkExceeded),
        "{:#?}",
        m.not_analyzed
    );
}

#[test]
fn the_byte_budget_is_checked_before_the_line_bound() {
    // Both are tiny and both would be passed by the first pair. The reason is
    // the byte budget's: it is decided first, and only one of the two is ever
    // spent.
    let s = edited(3);
    let opts = Options {
        max_total_diff_bytes: 100,
        max_total_diff_lines: 10,
        ..Options::default()
    };
    let m = build(&s, &opts);
    assert!(!m.not_analyzed.is_empty());
    assert!(
        m.not_analyzed
            .iter()
            .all(|n| n.reason == Reason::DiffBudgetExceeded),
        "{:#?}",
        m.not_analyzed
    );
    check_conservation(s.repo.path(), &m, &opts).expect("conserves");
}

#[test]
fn the_hunk_cap_is_checked_before_the_line_bound() {
    // Each file has three hunks; a cap of 4 is passed by f2. After that
    // nothing is diffed, so the line bound is never reached and the reason is
    // the cap's, for every later file.
    let body = |edit: bool| -> Vec<u8> {
        (0..30)
            .map(|i| {
                if edit && i % 10 == 5 {
                    format!("EDITED {i}\n")
                } else {
                    format!("line {i}\n")
                }
            })
            .collect::<String>()
            .into_bytes()
    };
    let mut repo = RepoBuilder::new();
    for p in ["f1.txt", "f2.txt", "f3.txt"] {
        repo.write(p, &[format!("{p}\n").as_bytes(), &body(false)].concat());
    }
    let base = repo.commit("base");
    for p in ["f1.txt", "f2.txt", "f3.txt"] {
        repo.write(p, &[format!("{p}\n").as_bytes(), &body(true)].concat());
    }
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let opts = Options {
        max_hunks: 4,
        max_total_diff_lines: 130,
        ..Options::default()
    };
    let m = build(&s, &opts);
    assert_eq!(
        listed(&m),
        [
            ("f2.txt", Reason::HunkCapExceeded),
            ("f3.txt", Reason::HunkCapExceeded),
        ]
    );
}

#[test]
fn a_line_bound_of_zero_is_a_usage_error() {
    let s = edited(1);
    match build_model(s.repo.path(), &s.base, &s.head, None, &work(0)) {
        Err(Error::Usage(m)) => assert!(m.contains("max_total_diff_lines"), "{m}"),
        other => panic!("expected a usage error, got {other:?}"),
    }
}

/// The shape that is slowest per byte (#40): a low-cardinality file with its
/// lines reversed, which defeats Histogram's chain limit. Sized small: the
/// bound counts lines, so a few thousand lines show what 500,000 would.
fn reversed(seed: usize) -> (Vec<u8>, Vec<u8>) {
    let line = |i: usize| format!("{}\n", (b'A' + ((i * seed + seed) % 64) as u8) as char);
    let old: Vec<String> = (0..3000).map(line).collect();
    let new: Vec<String> = old.iter().rev().cloned().collect();
    (old.concat().into_bytes(), new.concat().into_bytes())
}

#[test]
fn reversed_low_cardinality_files_spend_the_line_bound_in_one_pair() {
    let mut repo = RepoBuilder::new();
    let files: Vec<_> = [3, 5, 7].iter().map(|s| reversed(*s)).collect();
    for (i, (old, _)) in files.iter().enumerate() {
        repo.write(format!("r{i}.txt"), old);
    }
    let base = repo.commit("base");
    for (i, (_, new)) in files.iter().enumerate() {
        repo.write(format!("r{i}.txt"), new);
    }
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    // One pair is 6000 lines. The bound is exactly that, so the first pair is
    // diffed and the others are not.
    let opts = work(6000);
    let (m, checked) = with_timeout(Duration::from_secs(60), "reversed files", move || {
        let m = build(&s, &opts);
        let checked = check_conservation(s.repo.path(), &m, &opts);
        (m, checked)
    });
    assert!(has_line_hunks(&m, 0));
    assert_eq!(
        listed(&m),
        [
            ("r1.txt", Reason::DiffWorkExceeded),
            ("r2.txt", Reason::DiffWorkExceeded),
        ]
    );
    checked.expect("a degraded model conserves");
}
