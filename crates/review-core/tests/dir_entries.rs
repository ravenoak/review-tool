//! `Repo::read_dir_entries`: one directory of a commit's tree (M1.5a, R72).

use review_core::{DirRead, EntryKind, Error, Repo};
use review_testkit::{TreeEnt, WIDE_DIR, hostile_tree, tree_scenario, wide_directory};

fn names(read: &DirRead) -> Vec<(String, EntryKind)> {
    read.entries
        .iter()
        .map(|(n, k, _)| (String::from_utf8_lossy(n).into_owned(), *k))
        .collect()
}

fn commit_of(s: &review_testkit::Scenario, repo: &Repo) -> gix::ObjectId {
    repo.resolve_commit(&s.base).expect("base resolves")
}

#[test]
fn the_entries_have_the_kind_of_their_mode() {
    let s = tree_scenario(
        &[
            (b"d/file.txt", TreeEnt::Exec(b"x\n")),
            (b"d/link", TreeEnt::Symlink("file.txt")),
            (b"d/sub/inner.txt", TreeEnt::File(b"y\n")),
            (b"d/mod", TreeEnt::Gitlink),
        ],
        &[],
    );
    let repo = Repo::open(s.repo.path()).expect("opens");
    let commit = commit_of(&s, &repo);
    let read = repo.read_dir_entries(commit, b"d", 100).expect("reads");
    assert!(!read.truncated);
    assert_eq!(
        names(&read),
        vec![
            ("file.txt".to_owned(), EntryKind::Blob),
            ("link".to_owned(), EntryKind::Link),
            ("mod".to_owned(), EntryKind::Commit),
            ("sub".to_owned(), EntryKind::Tree),
        ]
    );
    // The root is the empty path.
    let root = repo.read_dir_entries(commit, b"", 100).expect("reads");
    assert_eq!(names(&root), vec![("d".to_owned(), EntryKind::Tree)]);
    // A nested directory.
    let sub = repo.read_dir_entries(commit, b"d/sub", 100).expect("reads");
    assert_eq!(names(&sub), vec![("inner.txt".to_owned(), EntryKind::Blob)]);
}

#[test]
fn a_directory_that_is_not_there_has_no_entries() {
    let s = tree_scenario(
        &[
            (b"d/file.txt", TreeEnt::File(b"x\n")),
            (b"d/link", TreeEnt::Symlink("sub")),
            (b"d/mod", TreeEnt::Gitlink),
        ],
        &[],
    );
    let repo = Repo::open(s.repo.path()).expect("opens");
    let commit = commit_of(&s, &repo);
    let empty = DirRead {
        entries: vec![],
        truncated: false,
    };
    for dir in [
        // Missing, a file, a symlink, a submodule, and a path through each.
        &b"nope"[..],
        b"d/nope",
        b"d/file.txt",
        b"d/link",
        b"d/mod",
        b"d/file.txt/x",
        b"d/link/x",
        b"d/mod/x",
        // Parts that name nothing: empty, `.` and `..`, a trailing slash.
        b"d//",
        b"d/",
        b"/d",
        b"./d",
        b"d/../d",
    ] {
        let read = repo.read_dir_entries(commit, dir, 100).expect("reads");
        assert_eq!(read, empty, "{}", String::from_utf8_lossy(dir));
    }
}

#[test]
fn the_cap_bounds_the_entries_and_says_when_it_cut() {
    let files: Vec<(Vec<u8>, TreeEnt)> = (0..10)
        .map(|n| (format!("d/f{n}.txt").into_bytes(), TreeEnt::File(b"x\n")))
        .collect();
    let base: Vec<(&[u8], TreeEnt)> = files.iter().map(|(p, e)| (p.as_slice(), *e)).collect();
    let s = tree_scenario(&base, &[]);
    let repo = Repo::open(s.repo.path()).expect("opens");
    let commit = commit_of(&s, &repo);
    let all = repo.read_dir_entries(commit, b"d", 10).expect("reads");
    assert_eq!(all.entries.len(), 10);
    assert!(!all.truncated, "exactly the cap is not a cut");
    let cut = repo.read_dir_entries(commit, b"d", 9).expect("reads");
    assert!(cut.truncated);
    // The first nine, in tree order.
    assert_eq!(cut.entries[..], all.entries[..9]);
    let none = repo.read_dir_entries(commit, b"d", 0).expect("reads");
    assert!(none.entries.is_empty() && none.truncated);
    let roomy = repo
        .read_dir_entries(commit, b"d", usize::MAX)
        .expect("reads");
    assert_eq!(roomy, all);
}

#[test]
fn a_huge_directory_returns_no_more_than_the_cap() {
    let s = wide_directory(100_000, 65_535);
    let repo = Repo::open(s.repo.path()).expect("opens");
    let commit = commit_of(&s, &repo);
    let read = repo
        .read_dir_entries(commit, WIDE_DIR.as_bytes(), 65_536)
        .expect("reads");
    assert_eq!(read.entries.len(), 65_536);
    assert!(read.truncated);
    assert!(
        read.entries.capacity() < 100_000,
        "{}",
        read.entries.capacity()
    );
}

#[test]
fn a_directory_entry_that_names_a_blob_is_an_error_not_an_empty_directory() {
    // `fake_dir` has a directory mode and names a blob (R34).
    let s = hostile_tree();
    let repo = Repo::open(s.repo.path()).expect("opens");
    let commit = commit_of(&s, &repo);
    let err = repo
        .read_dir_entries(commit, b"fake_dir/inner", 100)
        .expect_err("a lying tree entry");
    assert!(matches!(err, Error::Git(_)), "{err:?}");
    // The lying entry as the last part is a directory that cannot be read.
    let err = repo
        .read_dir_entries(commit, b"fake_dir", 100)
        .expect_err("a lying tree entry");
    assert!(matches!(err, Error::Git(_)), "{err:?}");
    // A file mode that names a tree is a file: no entries, as for any blob.
    let read = repo
        .read_dir_entries(commit, b"fake_blob", 100)
        .expect("reads");
    assert!(read.entries.is_empty());
}
