//! Tests for file-level changes: statuses, modes, similarity, oids, ordering,
//! and agreement with git on which paths changed.
//!
//! Renames are asserted by the per-scenario tests. Git is only the oracle for
//! the set of paths, run with `--no-renames`.

use std::collections::BTreeSet;

use gix::ObjectId;
use review_core::{
    DiffStats, Error, FileChange, Options, Repo, Status, changed_paths, file_changes,
};
use review_testkit::{
    EMPTY_BLOB_OID, GITLINK_OID, Scenario, TRAP_SENTINEL, attributes_in_base, basename_and_limit,
    binary_modified, config_trap, deleted, dir_file_swap, directory_rename, empty_file_added,
    empty_file_renamed, file_to_symlink, git_changed_paths, git_safe_scenarios, hostile_dir_modes,
    hostile_tree_diff, hostile_tree_swap, many_renames, mode_and_edit, mode_only,
    openable_scenarios, raw_byte_path, rename_edit, rename_pure, submodule_added, symlink_added,
};

const REG: u16 = 0o100644;
const EXE: u16 = 0o100755;
const LINK: u16 = 0o120000;
const GITLINK: u16 = 0o160000;
const TREE: u16 = 0o040000;

fn oid(hex: &str) -> ObjectId {
    ObjectId::from_hex(hex.as_bytes()).expect("not a hex oid")
}

/// Runs `file_changes` on a scenario's two commits.
fn run_with(s: &Scenario, opts: &Options) -> (Vec<FileChange>, DiffStats) {
    let repo = Repo::open(s.repo.path()).expect("open");
    let base = repo.resolve_commit(&s.base).expect("base");
    let head = repo.resolve_commit(&s.head).expect("head");
    file_changes(&repo, base, head, opts).expect("file_changes")
}

fn run(s: &Scenario) -> (Vec<FileChange>, DiffStats) {
    run_with(s, &Options::default())
}

/// The id of `path` at the scenario's base or head commit.
fn blob_at(s: &mut Scenario, head: bool, path: &str) -> ObjectId {
    let rev = if head { s.head.clone() } else { s.base.clone() };
    oid(s.repo.git(&["rev-parse", &format!("{rev}:{path}")]).trim())
}

fn the_only(changes: Vec<FileChange>) -> FileChange {
    assert_eq!(changes.len(), 1, "{changes:#?}");
    changes.into_iter().next().unwrap()
}

#[test]
fn rename_pure_is_an_exact_rename() {
    let mut s = rename_pure();
    let id = blob_at(&mut s, false, "a.txt");
    let (changes, stats) = run(&s);
    let c = the_only(changes);
    assert_eq!(c.status, Status::Renamed);
    assert_eq!(c.old_path.as_deref(), Some(b"a.txt".as_slice()));
    assert_eq!(c.new_path.as_deref(), Some(b"renamed_a.txt".as_slice()));
    assert_eq!((c.old_mode, c.new_mode), (Some(REG), Some(REG)));
    assert_eq!(c.similarity, None, "an exact rename has no score");
    assert_eq!((c.old_oid, c.new_oid), (Some(id), Some(id)));
    assert!(!stats.rename_limit_exceeded);
}

#[test]
fn rename_edit_has_a_similarity() {
    let mut s = rename_edit();
    let (old, new) = (
        blob_at(&mut s, false, "b.txt"),
        blob_at(&mut s, true, "b2.txt"),
    );
    let c = the_only(run(&s).0);
    assert_eq!(c.status, Status::Renamed);
    assert_eq!(c.old_path.as_deref(), Some(b"b.txt".as_slice()));
    assert_eq!(c.new_path.as_deref(), Some(b"b2.txt".as_slice()));
    assert_eq!((c.old_mode, c.new_mode), (Some(REG), Some(REG)));
    let score = c.similarity.expect("a fuzzy rename has a score");
    // One line of twenty differs: about 95 percent of 60000.
    assert!((50_000..60_000).contains(&score), "score {score}");
    assert_eq!((c.old_oid, c.new_oid), (Some(old), Some(new)));
    assert_ne!(old, new);
}

#[test]
fn mode_only_is_modified_with_equal_oids() {
    let mut s = mode_only();
    let id = blob_at(&mut s, false, "mode.sh");
    let c = the_only(run(&s).0);
    assert_eq!(c.status, Status::Modified);
    assert_eq!(c.old_path, c.new_path);
    assert_eq!(c.new_path.as_deref(), Some(b"mode.sh".as_slice()));
    assert_eq!((c.old_mode, c.new_mode), (Some(REG), Some(EXE)));
    assert_eq!((c.old_oid, c.new_oid), (Some(id), Some(id)));
    assert_eq!(c.similarity, None);
}

#[test]
fn mode_and_edit_changes_mode_and_oid() {
    let mut s = mode_and_edit();
    let (old, new) = (
        blob_at(&mut s, false, "modeedit.sh"),
        blob_at(&mut s, true, "modeedit.sh"),
    );
    let c = the_only(run(&s).0);
    assert_eq!(c.status, Status::Modified);
    assert_eq!((c.old_mode, c.new_mode), (Some(REG), Some(EXE)));
    assert_eq!((c.old_oid, c.new_oid), (Some(old), Some(new)));
    assert_ne!(old, new);
}

#[test]
fn empty_file_added_is_added_with_the_empty_blob() {
    let c = the_only(run(&empty_file_added()).0);
    assert_eq!(c.status, Status::Added);
    assert_eq!(c.new_path.as_deref(), Some(b"empty.txt".as_slice()));
    assert_eq!(c.old_path, None);
    assert_eq!((c.old_mode, c.new_mode), (None, Some(REG)));
    assert_eq!((c.old_oid, c.new_oid), (None, Some(oid(EMPTY_BLOB_OID))));
}

#[test]
fn symlink_added_has_the_link_mode() {
    let mut s = symlink_added();
    let id = blob_at(&mut s, true, "link");
    let c = the_only(run(&s).0);
    assert_eq!(c.status, Status::Added);
    assert_eq!(c.new_path.as_deref(), Some(b"link".as_slice()));
    assert_eq!((c.old_mode, c.new_mode), (None, Some(LINK)));
    assert_eq!((c.old_oid, c.new_oid), (None, Some(id)));
    assert_eq!(c.old_path, None);
    assert_eq!(c.similarity, None);
}

#[test]
fn file_to_symlink_is_a_type_change() {
    let mut s = file_to_symlink();
    let (old, new) = (
        blob_at(&mut s, false, "swap"),
        blob_at(&mut s, true, "swap"),
    );
    let c = the_only(run(&s).0);
    assert_eq!(c.status, Status::TypeChange);
    assert_eq!(c.old_path, c.new_path);
    assert_eq!((c.old_mode, c.new_mode), (Some(REG), Some(LINK)));
    assert_eq!((c.old_oid, c.new_oid), (Some(old), Some(new)));
}

#[test]
fn submodule_added_is_listed_without_reading_its_object() {
    // The gitlink's oid is not in the object store: `file_changes` returning
    // at all proves it did not try to read it.
    let c = the_only(run(&submodule_added()).0);
    assert_eq!(c.status, Status::Added);
    assert_eq!(c.new_path.as_deref(), Some(b"sub".as_slice()));
    assert_eq!((c.old_mode, c.new_mode), (None, Some(GITLINK)));
    assert_eq!(c.new_oid, Some(oid(GITLINK_OID)));
}

#[test]
fn deleted_has_only_the_old_side() {
    let mut s = deleted();
    let id = blob_at(&mut s, false, "gone.txt");
    let c = the_only(run(&s).0);
    assert_eq!(c.status, Status::Deleted);
    assert_eq!(c.old_path.as_deref(), Some(b"gone.txt".as_slice()));
    assert_eq!(c.new_path, None);
    assert_eq!((c.old_mode, c.new_mode), (Some(REG), None));
    assert_eq!((c.old_oid, c.new_oid), (Some(id), None));
}

#[test]
fn binary_modified_is_modified() {
    let mut s = binary_modified();
    let (old, new) = (
        blob_at(&mut s, false, "blob.bin"),
        blob_at(&mut s, true, "blob.bin"),
    );
    let c = the_only(run(&s).0);
    assert_eq!(c.status, Status::Modified);
    assert_eq!(c.old_path.as_deref(), Some(b"blob.bin".as_slice()));
    assert_eq!(c.new_path.as_deref(), Some(b"blob.bin".as_slice()));
    assert_eq!((c.old_mode, c.new_mode), (Some(REG), Some(REG)));
    assert_eq!((c.old_oid, c.new_oid), (Some(old), Some(new)));
    assert_ne!(old, new);
    assert_eq!(c.similarity, None);
}

#[test]
fn many_renames_are_all_found_by_default() {
    let mut s = many_renames();
    let ids: Vec<(ObjectId, ObjectId)> = (0..6)
        .map(|i| {
            (
                blob_at(&mut s, false, &format!("src{i}.txt")),
                blob_at(&mut s, true, &format!("dst{i}.txt")),
            )
        })
        .collect();
    let (changes, stats) = run(&s);
    assert!(!stats.rename_limit_exceeded);
    assert_eq!(changes.len(), 6, "{changes:#?}");
    for (i, c) in changes.iter().enumerate() {
        assert_eq!(c.status, Status::Renamed, "{c:?}");
        assert_eq!(c.old_path, Some(format!("src{i}.txt").into_bytes()));
        assert_eq!(c.new_path, Some(format!("dst{i}.txt").into_bytes()));
        assert_eq!((c.old_mode, c.new_mode), (Some(REG), Some(REG)));
        assert_eq!((c.old_oid, c.new_oid), (Some(ids[i].0), Some(ids[i].1)));
        // One line of twenty differs.
        let score = c.similarity.expect("a fuzzy rename has a score");
        assert!((45_000..60_000).contains(&score), "{c:?}");
    }
}

#[test]
fn rename_limit_flag() {
    let opts = Options {
        rename_limit: 2,
        ..Options::default()
    };
    let (changes, stats) = run_with(&many_renames(), &opts);
    assert!(stats.rename_limit_exceeded, "the limit was not reported");
    // No rename is guessed past the limit: every file is added or deleted.
    assert_eq!(changes.len(), 12, "{changes:#?}");
    assert!(
        changes
            .iter()
            .all(|c| matches!(c.status, Status::Added | Status::Deleted)),
        "{changes:#?}"
    );
}

#[test]
fn a_low_limit_is_not_reported_when_nothing_was_skipped() {
    // One exact rename needs no similarity check, so a limit of 2 is not hit.
    let opts = Options {
        rename_limit: 2,
        ..Options::default()
    };
    let (changes, stats) = run_with(&rename_pure(), &opts);
    assert_eq!(the_only(changes).status, Status::Renamed);
    assert!(!stats.rename_limit_exceeded);
}

#[test]
fn rename_percentage_is_honored() {
    // The edit leaves about 95 percent, so a threshold of 99 percent finds no rename.
    let opts = Options {
        rename_percentage: 0.99,
        ..Options::default()
    };
    let (changes, _) = run_with(&rename_edit(), &opts);
    assert_eq!(changes.len(), 2, "{changes:#?}");
    assert!(changes.iter().all(|c| c.status != Status::Renamed));
}

#[test]
fn directory_rename_entries_are_dropped() {
    let mut s = directory_rename();
    let ids: Vec<ObjectId> = ["one.txt", "two.txt"]
        .iter()
        .map(|n| blob_at(&mut s, false, &format!("olddir/{n}")))
        .collect();
    let (changes, _) = run(&s);
    assert_eq!(changes.len(), 2, "{changes:#?}");
    for ((c, name), id) in changes.iter().zip(["one.txt", "two.txt"]).zip(ids) {
        assert_eq!(c.status, Status::Renamed);
        assert_eq!(c.old_path, Some(format!("olddir/{name}").into_bytes()));
        assert_eq!(c.new_path, Some(format!("newdir/{name}").into_bytes()));
        assert_eq!((c.old_mode, c.new_mode), (Some(REG), Some(REG)));
        assert_eq!((c.old_oid, c.new_oid), (Some(id), Some(id)));
        assert_eq!(c.similarity, None, "an exact rename has no score");
    }
    assert!(no_tree_modes(&changes), "{changes:#?}");
}

fn no_tree_modes(changes: &[FileChange]) -> bool {
    changes
        .iter()
        .all(|c| c.old_mode != Some(TREE) && c.new_mode != Some(TREE))
}

#[test]
fn files_and_directories_that_swap_places_are_all_listed() {
    // `x` file to directory, `y` directory to file. Nothing may be hidden (I1).
    let (changes, _) = run(&dir_file_swap());
    assert!(no_tree_modes(&changes), "{changes:#?}");
    assert_eq!(touched(&changes), paths(&["x", "x/q", "y", "y/z"]));
}

#[test]
fn names_are_raw_bytes() {
    let (changes, _) = run(&raw_byte_path());
    let names: Vec<Vec<u8>> = changes
        .iter()
        .map(|c| c.new_path.clone().unwrap())
        .collect();
    // Sorted by bytes: 'a' < 'b' < 'e'.
    let expected: Vec<Vec<u8>> = vec![b"a\nb".to_vec(), b"bad\xffn".to_vec(), b"esc\x1bn".to_vec()];
    assert_eq!(names, expected);
    assert!(changes.iter().all(|c| c.status == Status::Added));
}

#[test]
fn attributes_in_the_repository_are_not_read() {
    // `.gitattributes` says `-diff` for every file, which would make rename
    // scoring read the files as binary. `crlf.txt` (CRLF) became `lf.txt` (LF)
    // with the same lines: as text they are about 93 percent alike, as binary
    // nothing matches. The tool ignores attributes, so it scores them as text.
    let c = the_only(run(&attributes_in_base()).0);
    assert_eq!(c.status, Status::Renamed);
    assert_eq!(c.old_path.as_deref(), Some(b"crlf.txt".as_slice()));
    assert_eq!(c.new_path.as_deref(), Some(b"lf.txt".as_slice()));
    let score = c.similarity.expect("a fuzzy rename has a score");
    assert!(
        score > 50_000,
        "scored as text, the CR does not count: {score}"
    );
}

#[test]
fn nothing_runs_in_the_config_trap() {
    let s = config_trap();
    let (changes, _) = run(&s);
    assert_eq!(touched(&changes), paths(&["a.txt", "dir/b.txt"]));
    assert!(
        !s.repo.path().join(TRAP_SENTINEL).exists(),
        "file_changes ran a program named by the repository"
    );
}

#[test]
fn an_empty_file_that_moves_is_a_deletion_and_an_addition() {
    // Git does not pair empty files, and neither do we (`track_empty` is off).
    let (changes, stats) = run(&empty_file_renamed());
    assert!(!stats.rename_limit_exceeded);
    assert_eq!(changes.len(), 2, "{changes:#?}");
    // Sorted by path bytes: "empty.txt" < "empty2.txt" ('.' < '2').
    let (gone, added) = (&changes[0], &changes[1]);
    assert_eq!(gone.status, Status::Deleted, "{changes:#?}");
    assert_eq!(gone.old_path.as_deref(), Some(b"empty.txt".as_slice()));
    assert_eq!(gone.old_oid, Some(oid(EMPTY_BLOB_OID)));
    assert_eq!(added.status, Status::Added, "{changes:#?}");
    assert_eq!(added.new_path.as_deref(), Some(b"empty2.txt".as_slice()));
    assert_eq!(added.new_oid, Some(oid(EMPTY_BLOB_OID)));
}

#[test]
fn same_name_renames_are_found_past_the_rename_limit() {
    // Files that keep their basename are paired before the limit applies, so
    // only the renames that need the all-pairs search are lost. The flag says
    // the search was cut short.
    let opts = Options {
        rename_limit: 1,
        ..Options::default()
    };
    let (changes, stats) = run_with(&basename_and_limit(), &opts);
    assert!(stats.rename_limit_exceeded);
    let renamed: Vec<(&[u8], &[u8])> = changes
        .iter()
        .filter(|c| c.status == Status::Renamed)
        .map(|c| {
            (
                c.old_path.as_deref().unwrap(),
                c.new_path.as_deref().unwrap(),
            )
        })
        .collect();
    let expected: Vec<(&[u8], &[u8])> = vec![
        (b"x/f0.txt", b"y/f0.txt"),
        (b"x/f1.txt", b"y/f1.txt"),
        (b"x/f2.txt", b"y/f2.txt"),
    ];
    assert_eq!(renamed, expected, "{changes:#?}");
    // The p/q files are plain deletions and additions.
    assert_eq!(changes.len(), 9, "{changes:#?}");
    assert_eq!(
        changes
            .iter()
            .filter(|c| matches!(c.status, Status::Added | Status::Deleted))
            .count(),
        6
    );
    // With the default limit all six are renames and nothing is flagged.
    let (all, stats) = run(&basename_and_limit());
    assert!(!stats.rename_limit_exceeded);
    assert_eq!(all.len(), 6);
    assert!(all.iter().all(|c| c.status == Status::Renamed));
    // And each one is paired with its own twin, not with another file of the
    // same shape: the count alone would pass with swapped pairs.
    let mut pairs: Vec<(&[u8], &[u8])> = all
        .iter()
        .map(|c| {
            (
                c.old_path.as_deref().unwrap(),
                c.new_path.as_deref().unwrap(),
            )
        })
        .collect();
    pairs.sort();
    let expected: Vec<(&[u8], &[u8])> = vec![
        (b"p0.txt", b"q0.txt"),
        (b"p1.txt", b"q1.txt"),
        (b"p2.txt", b"q2.txt"),
        (b"x/f0.txt", b"y/f0.txt"),
        (b"x/f1.txt", b"y/f1.txt"),
        (b"x/f2.txt", b"y/f2.txt"),
    ];
    assert_eq!(pairs, expected, "{all:#?}");
}

#[test]
fn invalid_options_are_a_usage_error() {
    let s = rename_pure();
    let repo = Repo::open(s.repo.path()).unwrap();
    let head = repo.resolve_commit(&s.head).unwrap();
    let base = repo.resolve_commit(&s.base).unwrap();
    let bad: Vec<(&str, Options)> = vec![
        (
            "rename_percentage",
            Options {
                rename_percentage: f32::NAN,
                ..Options::default()
            },
        ),
        (
            "rename_percentage",
            Options {
                rename_percentage: -0.1,
                ..Options::default()
            },
        ),
        (
            "rename_percentage",
            Options {
                rename_percentage: 1.5,
                ..Options::default()
            },
        ),
        (
            "rename_percentage",
            Options {
                rename_percentage: f32::INFINITY,
                ..Options::default()
            },
        ),
        (
            "rename_limit",
            Options {
                rename_limit: 0,
                ..Options::default()
            },
        ),
    ];
    for (field, opts) in bad {
        match file_changes(&repo, base, head, &opts) {
            Err(Error::Usage(msg)) => assert!(msg.contains(field), "{field}: {msg}"),
            other => panic!("{field} {opts:?}: expected Usage, got {other:?}"),
        }
    }
    // The ends of the range are valid.
    for p in [0.0, 1.0] {
        let opts = Options {
            rename_percentage: p,
            ..Options::default()
        };
        file_changes(&repo, base, head, &opts).unwrap_or_else(|e| panic!("{p}: {e}"));
    }
    file_changes(&repo, base, head, &Options::default()).expect("defaults are valid");
}

#[test]
fn the_same_commit_has_no_changes() {
    let s = rename_pure();
    let repo = Repo::open(s.repo.path()).unwrap();
    let head = repo.resolve_commit(&s.head).unwrap();
    let (changes, stats) = file_changes(&repo, head, head, &Options::default()).unwrap();
    assert!(changes.is_empty());
    assert!(!stats.rename_limit_exceeded);
}

#[test]
fn a_missing_object_is_a_git_error() {
    let s = rename_pure();
    let repo = Repo::open(s.repo.path()).unwrap();
    let head = repo.resolve_commit(&s.head).unwrap();
    let missing = oid("2222222222222222222222222222222222222222");
    let err = file_changes(&repo, missing, head, &Options::default()).unwrap_err();
    assert!(matches!(err, Error::Git(_)), "{err:?}");
}

#[test]
fn changes_are_sorted_by_path_bytes() {
    for (name, s) in openable_scenarios() {
        let (changes, _) = run(&s);
        let keys: Vec<&[u8]> = changes
            .iter()
            .map(|c| {
                c.new_path
                    .as_deref()
                    .or(c.old_path.as_deref())
                    .expect("a change with no path")
            })
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted, "{name}");
    }
}

/// Every path a set of changes touches, old and new.
fn touched(changes: &[FileChange]) -> BTreeSet<Vec<u8>> {
    changes
        .iter()
        .flat_map(|c| [c.old_path.clone(), c.new_path.clone()])
        .flatten()
        .collect()
}

fn paths(names: &[&str]) -> BTreeSet<Vec<u8>> {
    names.iter().map(|n| n.as_bytes().to_vec()).collect()
}

#[test]
fn agrees_with_git_name_status() {
    // Only scenarios on the git-safe allowlist (R17b). `config_trap` and
    // `poisoned` are never listed there, so git never reads their config.
    let safe = git_safe_scenarios();
    let total = safe.len();
    let mut checked = 0;
    for (name, s) in safe {
        let (changes, _) = run(&s);
        let ours = touched(&changes);
        let git = git_changed_paths(s.repo.path(), &s.base, &s.head);
        assert_eq!(ours, git, "{name}");
        checked += 1;
    }
    assert_eq!(checked, total);
    // The allowlist is not allowed to shrink silently.
    assert!(total >= 22, "only {total} scenarios are git-safe");
}

/// R34: an entry that lies about its object is a change like any other, with
/// the mode and the id the tree gave it. Before R34 the walk failed with
/// `Error::Git` (a directory mode that names a blob cannot be entered) and
/// stopped every other change with it. No git runs here: the scenario is a
/// trap (R17b).
#[test]
fn a_lying_entry_is_a_change_and_not_an_error() {
    let s = hostile_tree_diff();
    let (changes, _) = run(&s);
    let got: Vec<(String, Status, Option<u16>, Option<u16>)> = changes
        .iter()
        .map(|c| {
            (
                String::from_utf8(c.new_path.clone().or(c.old_path.clone()).unwrap()).unwrap(),
                c.status,
                c.old_mode,
                c.new_mode,
            )
        })
        .collect();
    let expected = [
        ("a_ok.txt", Status::Modified, Some(REG), Some(REG)),
        ("fake_blob", Status::Added, None, Some(REG)),
        ("fake_dir", Status::Added, None, Some(TREE)),
        ("moved", Status::Modified, Some(TREE), Some(TREE)),
        ("moved/inner.txt", Status::Deleted, Some(REG), None),
        ("z_ok.txt", Status::Modified, Some(REG), Some(REG)),
    ]
    .map(|(p, s, o, n)| (p.to_owned(), s, o, n));
    assert_eq!(got, expected);
    // Every change names the object the tree named, on the sides it has.
    for c in &changes {
        assert_eq!(c.old_oid.is_some(), c.old_mode.is_some(), "{c:?}");
        assert_eq!(c.new_oid.is_some(), c.new_mode.is_some(), "{c:?}");
    }
}

/// A path is one change. A file and a lying directory-mode entry at the same
/// path, one on each side, make a type change, and the file is not paired with
/// another path by the rename search.
#[test]
fn a_file_and_a_lying_entry_at_one_path_are_one_type_change() {
    let s = hostile_tree_swap();
    let (changes, _) = run(&s);
    let got: Vec<(String, Status, Option<u16>, Option<u16>)> = changes
        .iter()
        .map(|c| {
            (
                String::from_utf8(c.new_path.clone().or(c.old_path.clone()).unwrap()).unwrap(),
                c.status,
                c.old_mode,
                c.new_mode,
            )
        })
        .collect();
    let expected = [
        ("moved_a.txt", Status::Added, None, Some(REG)),
        ("swap_a", Status::TypeChange, Some(REG), Some(TREE)),
        ("swap_b", Status::TypeChange, Some(TREE), Some(REG)),
    ]
    .map(|(p, s, o, n)| (p.to_owned(), s, o, n));
    assert_eq!(got, expected);
    // A path is named by one change only, as the verifier requires: the three
    // changes name four paths (`swap_a` and `swap_b` once each, on both sides).
    let mut named: Vec<Vec<u8>> = Vec::new();
    for c in &changes {
        let own: BTreeSet<&Vec<u8>> = c.old_path.iter().chain(c.new_path.iter()).collect();
        named.extend(own.into_iter().cloned());
    }
    let unique: BTreeSet<&Vec<u8>> = named.iter().collect();
    assert_eq!(named.len(), unique.len(), "{named:?}");
}

/// A directory type with permission bits (040755) that names a blob is walked
/// like a directory, so it must be reported like any entry that lies, on the
/// side or sides it is on (F1).
#[test]
fn a_directory_mode_with_permission_bits_that_lies_is_a_change() {
    let s = hostile_dir_modes();
    let (changes, _) = run(&s);
    let got: Vec<(String, Status, Option<u16>, Option<u16>)> = changes
        .iter()
        .map(|c| {
            (
                String::from_utf8(c.new_path.clone().or(c.old_path.clone()).unwrap()).unwrap(),
                c.status,
                c.old_mode,
                c.new_mode,
            )
        })
        .collect();
    let odd = 0o040755;
    let expected = [
        ("odd_add", Status::Added, None, Some(odd)),
        ("odd_del", Status::Deleted, Some(odd), None),
        ("odd_mod", Status::Modified, Some(odd), Some(odd)),
        ("x.txt", Status::Modified, Some(REG), Some(REG)),
    ]
    .map(|(p, s, o, n)| (p.to_owned(), s, o, n));
    assert_eq!(got, expected);
    assert_eq!(
        paths_of(&s),
        paths(&["odd_add", "odd_del", "odd_mod", "x.txt"])
    );
}

#[test]
fn changed_paths_names_the_lying_entries() {
    let s = hostile_tree_diff();
    assert_eq!(
        paths_of(&s),
        paths(&[
            "a_ok.txt",
            "fake_blob",
            "fake_dir",
            "moved",
            "moved/inner.txt",
            "z_ok.txt"
        ])
    );
}

// ---- changed_paths: the tree diff with rename tracking off (ADR 0009, b) ----

fn paths_of(s: &Scenario) -> BTreeSet<Vec<u8>> {
    let repo = Repo::open(s.repo.path()).expect("open");
    let base = repo.resolve_commit(&s.base).expect("base");
    let head = repo.resolve_commit(&s.head).expect("head");
    changed_paths(&repo, base, head, &Options::default()).expect("changed_paths")
}

#[test]
fn changed_paths_names_both_sides_of_a_rename() {
    let s = rename_pure();
    let (changes, _) = run(&s);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].status, Status::Renamed);
    let paths = paths_of(&s);
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths.contains(changes[0].old_path.as_deref().unwrap()));
    assert!(paths.contains(changes[0].new_path.as_deref().unwrap()));
}

#[test]
fn changed_paths_matches_git_on_the_git_safe_scenarios() {
    let mut compared = 0;
    for (name, s) in git_safe_scenarios() {
        // The plain two-tree diff: no merge base is involved.
        assert_eq!(
            paths_of(&s),
            git_changed_paths(s.repo.path(), &s.base, &s.head),
            "{name}"
        );
        compared += 1;
    }
    assert!(compared >= 30, "only {compared} scenarios compared");
}

#[test]
fn changed_paths_lists_files_not_directories() {
    // A directory rename and a file/directory swap: only files are named.
    for s in [directory_rename(), dir_file_swap()] {
        let paths = paths_of(&s);
        assert_eq!(paths, git_changed_paths(s.repo.path(), &s.base, &s.head));
    }
}

#[test]
fn changed_paths_has_no_paths_for_equal_trees() {
    let mut repo = review_testkit::RepoBuilder::new();
    repo.write("a.txt", b"one\n");
    let only = repo.commit("only");
    let s = Scenario {
        repo,
        base: only.clone(),
        head: only,
    };
    assert!(paths_of(&s).is_empty());
}

// ---- the rename search never reads a blob over the cap (R29) ----

/// `lines` lines that start with `tag`, one per line.
fn text(tag: &str, lines: usize, edit: Option<usize>) -> Vec<u8> {
    (0..lines)
        .map(|i| {
            if edit == Some(i) {
                format!("{tag} EDITED line {i}\n")
            } else {
                format!("{tag} line {i}\n")
            }
        })
        .collect::<String>()
        .into_bytes()
}

/// `from` holds `old` at base and is gone at head, `to` holds `new` at head:
/// a rename, if the search looks.
fn move_with(from: &str, old: &[u8], to: &str, new: &[u8]) -> Scenario {
    let mut repo = review_testkit::RepoBuilder::new();
    repo.write(from, old);
    repo.write("keep.txt", b"keep\n");
    let base = repo.commit("base");
    repo.remove(from);
    repo.write(to, new);
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

fn cap(bytes: u64) -> Options {
    Options {
        max_blob_bytes: bytes,
        ..Options::default()
    }
}

#[test]
fn a_fuzzy_rename_of_blobs_over_the_cap_is_not_searched_for() {
    // 40 lines of about 15 bytes: 600 bytes, over a cap of 300.
    let s = move_with(
        "dir1/old_name.txt",
        &text("big", 40, None),
        "dir2/new_name.txt",
        &text("big", 40, Some(20)),
    );
    // Control: under the cap it is one rename (a similar file, a new name).
    let (changes, stats) = run_with(&s, &cap(100_000));
    assert_eq!(the_only(changes).status, Status::Renamed);
    assert!(!stats.rename_search_skipped_over_cap);
    assert!(stats.largest_rename_read > 300, "{stats:?}");

    let (changes, stats) = run_with(&s, &cap(300));
    assert_eq!(changes.len(), 2, "{changes:#?}");
    // By path: dir1/old_name.txt (deleted), then dir2/new_name.txt (added).
    assert_eq!(changes[0].status, Status::Deleted, "{changes:#?}");
    assert_eq!(changes[1].status, Status::Added, "{changes:#?}");
    assert!(stats.rename_search_skipped_over_cap, "{stats:?}");
    assert_eq!(stats.largest_rename_read, 0, "a blob over the cap was read");
}

#[test]
fn the_rename_search_never_reads_more_than_the_cap() {
    // Blobs of 600 bytes on both sides, and a small pair that does rename.
    let mut repo = review_testkit::RepoBuilder::new();
    repo.write("a/big_old.txt", &text("big", 40, None));
    repo.write("a/small_old.txt", &text("small", 6, None));
    repo.write("keep.txt", b"keep\n");
    let base = repo.commit("base");
    repo.remove("a/big_old.txt");
    repo.remove("a/small_old.txt");
    repo.write("b/big_new.txt", &text("big", 40, Some(3)));
    repo.write("b/small_new.txt", &text("small", 6, Some(3)));
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let (changes, stats) = run_with(&s, &cap(300));
    // The small pair is still a rename.
    let renamed: Vec<_> = changes
        .iter()
        .filter(|c| c.status == Status::Renamed)
        .collect();
    assert_eq!(renamed.len(), 1, "{changes:#?}");
    assert_eq!(
        renamed[0].new_path.as_deref(),
        Some(b"b/small_new.txt".as_slice())
    );
    // The big pair is an addition and a deletion.
    assert_eq!(changes.len(), 3, "{changes:#?}");
    assert!(stats.rename_search_skipped_over_cap, "{stats:?}");
    assert!(stats.largest_rename_read <= 300, "{stats:?}");
    assert!(stats.largest_rename_read > 0, "{stats:?}");
}

#[test]
fn an_exact_rename_of_a_blob_over_the_cap_is_found_without_a_read() {
    let s = move_with(
        "dir1/old_name.txt",
        &text("big", 40, None),
        "dir2/new_name.txt",
        &text("big", 40, None),
    );
    let (changes, stats) = run_with(&s, &cap(300));
    let c = the_only(changes);
    assert_eq!(c.status, Status::Renamed);
    assert_eq!(c.similarity, None, "an exact rename has no score");
    assert_eq!(c.old_path.as_deref(), Some(b"dir1/old_name.txt".as_slice()));
    assert_eq!(c.new_path.as_deref(), Some(b"dir2/new_name.txt".as_slice()));
    assert_eq!(stats.largest_rename_read, 0, "{stats:?}");
    assert!(!stats.rename_search_skipped_over_cap, "{stats:?}");
}

#[test]
fn exact_renames_of_big_blobs_pair_one_to_one_and_prefer_the_same_name() {
    // Two copies of one big blob, two destinations. Git pairs a source once,
    // and prefers the destination with the same file name.
    let big = text("big", 40, None);
    let mut repo = review_testkit::RepoBuilder::new();
    repo.write("x/same.txt", &big);
    repo.write("x/other.txt", &big);
    let base = repo.commit("base");
    repo.remove("x/same.txt");
    repo.remove("x/other.txt");
    repo.write("y/same.txt", &big);
    repo.write("y/different.txt", &big);
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let (changes, _) = run_with(&s, &cap(300));
    type Pair<'a> = (Option<&'a [u8]>, Option<&'a [u8]>, Status);
    let pairs: Vec<Pair> = changes
        .iter()
        .map(|c| (c.old_path.as_deref(), c.new_path.as_deref(), c.status))
        .collect();
    assert!(
        pairs.contains(&(
            Some(b"x/same.txt".as_slice()),
            Some(b"y/same.txt".as_slice()),
            Status::Renamed
        )),
        "{pairs:#?}"
    );
    assert!(
        pairs.contains(&(
            Some(b"x/other.txt".as_slice()),
            Some(b"y/different.txt".as_slice()),
            Status::Renamed
        )),
        "{pairs:#?}"
    );
    assert_eq!(changes.len(), 2, "{pairs:#?}");
}

#[test]
fn two_different_big_files_do_not_match_each_other() {
    // The failure a store that returns empty data for big blobs would cause:
    // two unrelated big files looking 100 percent alike.
    let s = move_with(
        "gone.txt",
        &text("alpha", 40, None),
        "arrived.txt",
        &text("omega", 40, None),
    );
    let (changes, stats) = run_with(&s, &cap(300));
    assert_eq!(changes.len(), 2, "{changes:#?}");
    assert!(
        changes.iter().all(|c| c.status != Status::Renamed),
        "{changes:#?}"
    );
    assert!(stats.rename_search_skipped_over_cap);
}

#[test]
fn a_big_file_added_with_nothing_deleted_does_not_flag_the_search() {
    let mut repo = review_testkit::RepoBuilder::new();
    repo.write("keep.txt", b"keep\n");
    let base = repo.commit("base");
    repo.write("big_new.txt", &text("big", 40, None));
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let (changes, stats) = run_with(&s, &cap(300));
    assert_eq!(the_only(changes).status, Status::Added);
    assert!(!stats.rename_search_skipped_over_cap, "{stats:?}");
    assert_eq!(stats.largest_rename_read, 0);
}
