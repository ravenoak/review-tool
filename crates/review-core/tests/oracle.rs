//! A second reader of the trees, to check the engine and the verifier against
//! (F3 of the review of R34).
//!
//! The verifier lists the changed paths with the same walk the engine uses
//! (`LenientTrees`, `tree_changes`). If that walk drops an entry, the model and
//! the check drop it together and still agree. So the oracle here shares
//! nothing with them: it opens the repository with gix, reads every tree of
//! both commits with a plain strict reader (`TreeRefIter` on the object's bytes)
//! and lists every leaf entry with its mode and object id. A directory-type
//! entry that names an object that is not a tree is a leaf, named by the oracle
//! itself. It is never entered and never dropped.
//!
//! Every entry that differs between the two trees must then be in the model's
//! files, on the side where it exists, with the same mode and object id. A
//! rename or a type change names the same paths, so the pairing does not
//! matter.
//!
//! Nothing here runs git on a scenario (R17b). Objects are written through gix.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::time::Duration;

use proptest::prelude::*;
use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};
use review_core::model::Model;
use review_core::{Error, Options, build_model, check_conservation};
use review_testkit::{
    GITLINK_OID, RepoBuilder, hostile_dir_modes, openable_scenarios, with_timeout,
};

/// Seeds of failing proptest cases are saved here and replayed first.
const REGRESSIONS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/proptest-regressions/oracle.txt"
);

/// A leaf of the oracle's listing: the raw mode, as the tree holds it, and the
/// object id the entry names.
type Leaf = (u16, gix::ObjectId);
type Leaves = BTreeMap<Vec<u8>, Leaf>;

fn open(path: &std::path::Path) -> gix::Repository {
    gix::open_opts(path, gix::open::Options::isolated()).expect("open")
}

/// Every leaf of the tree of `commit`, by path.
fn leaves_of_commit(repo: &gix::Repository, commit: gix::ObjectId) -> Leaves {
    let tree = repo
        .find_commit(commit)
        .expect("the commit is in the repository")
        .tree_id()
        .expect("the commit names a tree")
        .detach();
    let mut out = Leaves::new();
    walk(repo, tree, &[], &mut out);
    out
}

fn walk(repo: &gix::Repository, tree: gix::ObjectId, prefix: &[u8], out: &mut Leaves) {
    let object = repo.find_object(tree).expect("a tree is in the repository");
    assert_eq!(
        object.kind,
        gix::object::Kind::Tree,
        "the oracle walks trees"
    );
    for entry in gix::objs::TreeRefIter::from_bytes(&object.data, tree.kind()) {
        let entry = entry.expect("the oracle reads strictly: a tree must parse");
        let mut path = prefix.to_vec();
        if !path.is_empty() {
            path.push(b'/');
        }
        path.extend_from_slice(entry.filename);
        let mode = entry.mode.value();
        let oid = entry.oid.to_owned();
        // The type bits say directory (040000, 040755, ...): the tree walk of
        // the engine enters by exactly this. The object says what it is.
        if mode & 0o170000 == 0o040000 {
            let header = repo
                .find_header(oid)
                .expect("the object of a directory entry is in the repository");
            if header.kind() == gix::object::Kind::Tree {
                walk(repo, oid, &path, out);
                continue;
            }
        }
        let clash = out.insert(path, (mode, oid));
        assert!(clash.is_none(), "a path appears once in a tree");
    }
}

fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex"))
        .collect()
}

/// Whether two sides of a path are the same entry. They are if they are equal,
/// and also if both have a directory type and name the same object: git does
/// not tell directory modes apart (040000 and 040755 are one directory, and the
/// tree diff lists a directory only by its object id), and the same object on
/// both sides hides no change. This holds for a real tree and for an entry that
/// names a blob.
fn same_entry(before: Option<Leaf>, after: Option<Leaf>) -> bool {
    let dir = |mode: u16| mode & 0o170000 == 0o040000;
    match (before, after) {
        (Some((m1, o1)), Some((m2, o2))) => {
            (m1, o1) == (m2, o2) || (dir(m1) && dir(m2) && o1 == o2)
        }
        (a, b) => a == b,
    }
}

/// What is wrong with the model by the oracle, if anything: every entry that
/// differs between the two trees must be a file of the model on the side where
/// it exists, with the same mode and object id.
fn disagreement(model: &Model, old: &Leaves, new: &Leaves) -> Option<String> {
    let side_is_named = |old_side: bool, path: &[u8], (mode, oid): Leaf| {
        model.files.iter().any(|f| {
            let (hex, file_mode, file_oid) = if old_side {
                (&f.old_path_bytes_hex, &f.old_mode, &f.old_oid)
            } else {
                (&f.new_path_bytes_hex, &f.new_mode, &f.new_oid)
            };
            hex.as_deref().map(unhex).as_deref() == Some(path)
                && file_mode.as_deref() == Some(format!("{mode:o}").as_str())
                && file_oid.as_deref() == Some(oid.to_string().as_str())
        })
    };
    let paths: std::collections::BTreeSet<&Vec<u8>> = old.keys().chain(new.keys()).collect();
    for path in paths {
        let (before, after) = (old.get(path).copied(), new.get(path).copied());
        if same_entry(before, after) {
            continue;
        }
        for (old_side, leaf) in [(true, before), (false, after)] {
            if let Some(leaf) = leaf
                && !side_is_named(old_side, path, leaf)
            {
                return Some(format!(
                    "{} is not in the model on its {} side as {:o} {}",
                    String::from_utf8_lossy(path),
                    if old_side { "old" } else { "new" },
                    leaf.0,
                    leaf.1,
                ));
            }
        }
    }
    None
}

/// The listing of both sides of the model's range, and what the oracle thinks
/// of the model. Also returns how many entries differ.
fn judge(repo: &gix::Repository, model: &Model) -> (Option<String>, usize) {
    let id = |hex: &str| gix::ObjectId::from_hex(hex.as_bytes()).expect("a full oid");
    let old = leaves_of_commit(repo, id(&model.revisions.merge_base));
    let new = leaves_of_commit(repo, id(&model.revisions.head));
    let differing = old
        .keys()
        .chain(new.keys())
        .filter(|p| !same_entry(old.get(*p).copied(), new.get(*p).copied()))
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    (disagreement(model, &old, &new), differing)
}

// ---- the registry ----

#[test]
fn the_oracle_agrees_with_the_model_of_every_scenario() {
    let opts = Options::default();
    let mut seen = 0;
    let mut differing = 0;
    for (name, s) in openable_scenarios() {
        if name == "unrelated" {
            continue;
        }
        let model = build_model(s.repo.path(), &s.base, &s.head, None, &opts)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let repo = open(s.repo.path());
        let (bad, n) = judge(&repo, &model);
        assert_eq!(bad, None, "{name}");
        differing += n;
        seen += 1;
    }
    assert!(seen >= 30, "only {seen} scenarios checked");
    assert!(differing >= 30, "the oracle found only {differing} changes");
}

/// The oracle sees the entries that the engine once dropped (F1), so it is not
/// agreeing with a model by finding nothing.
#[test]
fn the_oracle_lists_a_directory_mode_with_permission_bits_that_names_a_blob() {
    let s = hostile_dir_modes();
    let repo = open(s.repo.path());
    let model = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
    let old = leaves_of_commit(
        &repo,
        gix::ObjectId::from_hex(model.revisions.merge_base.as_bytes()).unwrap(),
    );
    let new = leaves_of_commit(
        &repo,
        gix::ObjectId::from_hex(model.revisions.head.as_bytes()).unwrap(),
    );
    let modes = |l: &Leaves, name: &str| l.get(name.as_bytes()).map(|(m, _)| *m);
    assert_eq!(modes(&old, "odd_del"), Some(0o040755));
    assert_eq!(modes(&new, "odd_add"), Some(0o040755));
    assert_eq!(modes(&old, "odd_mod"), Some(0o040755));
    assert_eq!(modes(&new, "odd_mod"), Some(0o040755));
    assert_eq!(disagreement(&model, &old, &new), None);
    // A model without the entry is what the oracle is for.
    let mut dropped = model.clone();
    let at = dropped
        .files
        .iter()
        .position(|f| f.new_path.as_deref() == Some("odd_add"))
        .expect("the model lists odd_add");
    dropped.files.remove(at);
    assert!(
        disagreement(&dropped, &old, &new)
            .expect("the oracle sees the gap")
            .contains("odd_add")
    );
}

// ---- random trees ----

/// The modes of the entries, from honest to odd: 040755 and 040700 are
/// directory types with permission bits, 100664 a file with other bits.
const MODES: [&str; 9] = [
    "100644", "100755", "100664", "120000", "160000", "40000", "40755", "40700", "100600",
];
const NAMES: [&str; 4] = ["a", "b", "c", "d"];

/// An entry of a random tree: absent, or a mode and an object. `object` picks
/// a blob (0 to 2), a real tree (3, 4) or an id that is no object (5, for a
/// gitlink only).
#[derive(Clone, Copy, Debug)]
struct Slot {
    present: bool,
    mode: usize,
    object: usize,
}

fn slot() -> impl Strategy<Value = Slot> {
    (0..4usize, 0..MODES.len(), 0..6usize).prop_map(|(p, mode, object)| Slot {
        present: p != 0,
        mode,
        object,
    })
}

struct Objects {
    blobs: [gix::ObjectId; 3],
    trees: [gix::ObjectId; 2],
    gitlink: gix::ObjectId,
}

fn objects(repo: &gix::Repository) -> Objects {
    let blobs = [b"one\n".as_slice(), b"two\n", b"three\n"]
        .map(|bytes| repo.write_blob(bytes).expect("blob").detach());
    let tree_of = |blob: gix::ObjectId, name: &str| {
        let tree = gix::objs::Tree {
            entries: vec![gix::objs::tree::Entry {
                mode: gix::objs::tree::EntryKind::Blob.into(),
                filename: name.into(),
                oid: blob,
            }],
        };
        repo.write_object(&tree).expect("tree").detach()
    };
    Objects {
        blobs,
        trees: [tree_of(blobs[0], "x"), tree_of(blobs[1], "x")],
        gitlink: gix::ObjectId::from_hex(GITLINK_OID.as_bytes()).expect("gitlink id"),
    }
}

/// The tree of these slots, written with the raw modes: `gix::objs::Tree`
/// writes the mode as it is given, so a mode that no git client writes is
/// possible.
fn write_tree(repo: &gix::Repository, o: &Objects, slots: &[Slot; 4]) -> gix::ObjectId {
    let mut entries = Vec::new();
    for (name, s) in NAMES.iter().zip(slots) {
        if !s.present {
            continue;
        }
        let mode_text = MODES[s.mode];
        let oid = if mode_text == "160000" {
            if s.object >= 3 {
                o.gitlink
            } else {
                o.blobs[s.object]
            }
        } else {
            match s.object {
                0..=2 => o.blobs[s.object],
                3 | 4 => o.trees[s.object - 3],
                _ => o.blobs[0],
            }
        };
        let mode = gix::objs::tree::EntryMode::from_bytes(format!("{mode_text} ").as_bytes())
            .expect("a mode");
        entries.push(gix::objs::tree::Entry {
            mode,
            filename: (*name).into(),
            oid,
        });
    }
    repo.write_object(&gix::objs::Tree { entries })
        .expect("tree")
        .detach()
}

fn commit(
    repo: &gix::Repository,
    tree: gix::ObjectId,
    parent: Option<gix::ObjectId>,
) -> gix::ObjectId {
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

/// Random trees with odd modes, in two commits. Each range either gives a
/// model or fails closed with `Error::Git`: a change is never dropped without
/// a word. A model that builds passes `check`, and the oracle agrees that every
/// entry that differs is in it.
#[test]
fn random_trees_with_odd_modes_never_drop_a_change() {
    const CASES: u32 = 512;
    let outcome = with_timeout(
        // About 5 s in a debug build here (512 cases); the limit is 20 times that.
        Duration::from_secs(120),
        "random trees with odd modes",
        move || {
            let fixture = RepoBuilder::new();
            let git = open(fixture.path());
            let objs = objects(&git);
            let opts = Options::default();
            let built = Cell::new(0u32);
            let closed = Cell::new(0u32);
            let lies = Cell::new(0u32);
            let changes = Cell::new(0usize);
            let mut runner = TestRunner::new(Config {
                cases: CASES,
                failure_persistence: Some(Box::new(FileFailurePersistence::Direct(REGRESSIONS))),
                ..Config::default()
            });
            let side = || prop::array::uniform4(slot());
            runner
                .run(&(side(), side()), |(before, after)| {
                    let base = commit(&git, write_tree(&git, &objs, &before), None);
                    let head = commit(&git, write_tree(&git, &objs, &after), Some(base));
                    let model = match build_model(
                        fixture.path(),
                        &base.to_string(),
                        &head.to_string(),
                        None,
                        &opts,
                    ) {
                        Ok(model) => model,
                        Err(Error::Git(_)) => {
                            closed.set(closed.get() + 1);
                            return Ok(());
                        }
                        Err(other) => {
                            return Err(TestCaseError::fail(format!("not fail-closed: {other:?}")));
                        }
                    };
                    built.set(built.get() + 1);
                    if model
                        .not_analyzed
                        .iter()
                        .any(|n| n.reason == review_core::model::Reason::BadObject)
                    {
                        lies.set(lies.get() + 1);
                    }
                    let checked = check_conservation(fixture.path(), &model, &opts);
                    prop_assert!(checked.is_ok(), "check: {checked:?}");
                    let (bad, n) = judge(&git, &model);
                    changes.set(changes.get() + n);
                    prop_assert!(bad.is_none(), "oracle: {bad:?}");
                    Ok(())
                })
                .unwrap();
            (built.get(), closed.get(), lies.get(), changes.get())
        },
    );
    let (built, closed, lies, changes) = outcome;
    println!(
        "random_trees_with_odd_modes_never_drop_a_change: {built} built, {closed} failed closed, {lies} with a lying entry, {changes} changed entries"
    );
    assert!(built >= CASES / 2, "only {built} cases built a model");
    assert!(lies >= CASES / 8, "only {lies} cases had a lying entry");
    assert!(changes > 0);
}
