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
                message.contains(&format!("more than the limit of {limit} changed files")),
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
