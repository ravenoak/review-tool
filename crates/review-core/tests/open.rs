//! Tests for the hardened open, revision resolution, merge-base and file reads.
//!
//! The first group proves the security properties of `Repo::open` (I2): repo
//! config is ignored, nothing runs, replace refs and alternates do not change
//! what is read. The second group covers revisions and reads.

use gix::ObjectId;
use review_core::repo::{hardened_options, reject_repo_local};
use review_core::{Error, Found, Options, Repo, build_model, check_conservation};

/// A cap for reads of small fixture files.
const READ_CAP: u64 = 1 << 20;
use review_testkit::{
    BASIC_HEAD_BYTES, BASIC_PATH, HOSTILE_DIR_ENTRY, HOSTILE_FILE_ENTRY, REPLACE_ORIGINAL,
    REPLACE_PATH, RepoBuilder, TRAP_SENTINEL, annotated_tag, bare, config_trap, diverged,
    hostile_tree, lying_commit_graph, reftable, replace_ref, sha256, shallow, unrelated,
    with_alternates, with_grafts,
};

fn oid(hex: &str) -> ObjectId {
    ObjectId::from_hex(hex.as_bytes()).expect("not a hex oid")
}

fn open(path: &std::path::Path) -> Repo {
    Repo::open(path).unwrap_or_else(|e| panic!("open {path:?}: {e}"))
}

// ---- security properties ----

/// Every key that could name a program, plus `include.path` and an identity.
const TRAP_KEYS: &[&str] = &[
    "core.fsmonitor",
    "core.hooksPath",
    "core.editor",
    "diff.x.textconv",
    "filter.y.smudge",
    "user.name",
    "include.path",
];

#[test]
fn repo_local_config_is_filtered() {
    let scenario = config_trap();
    let path = scenario.repo.path();

    // Our options, with our filter: no repo-local value is eligible.
    let hardened = gix::open_opts(path, hardened_options()).expect("hardened open");
    let snap = hardened.config_snapshot();
    for key in TRAP_KEYS {
        let mut reject = reject_repo_local;
        let value = snap.plumbing().string_filter(*key, &mut reject);
        assert!(
            value.is_none(),
            "{key} leaked through the filter: {value:?}"
        );
    }

    // The filter that `open` installs gates gix's own lookups of programs.
    // (The `string_filter` check above passes with any filter on the open.)
    assert!(
        matches!(snap.trusted_program("core.editor"), Ok(None)),
        "open did not install the repo-local filter"
    );

    // The control: `isolated()` alone sees every key. Without this, the
    // filter test above would pass on a fixture that holds no traps.
    let plain = gix::open_opts(path, gix::open::Options::isolated()).expect("plain open");
    let snap = plain.config_snapshot();
    for key in TRAP_KEYS {
        assert!(
            snap.string(*key).is_some(),
            "{key} is not in the trap config, so the filter test proves nothing"
        );
    }
    assert!(
        matches!(snap.trusted_program("core.editor"), Ok(Some(_))),
        "without the filter gix would trust the editor, so the check above proves something"
    );
}

#[test]
fn nothing_is_executed() {
    let scenario = config_trap();
    let path = scenario.repo.path();

    let repo = open(path);
    let base = repo.resolve_commit(&scenario.base).expect("resolve base");
    let head = repo.resolve_commit("HEAD").expect("resolve HEAD");
    assert_eq!(head, oid(&scenario.head));
    repo.merge_base(base, head).expect("merge base");
    let (_, bytes) = repo
        .read_at(head, BASIC_PATH, READ_CAP)
        .expect("read")
        .expect("present");
    assert_eq!(bytes, BASIC_HEAD_BYTES);

    assert!(
        !path.join(TRAP_SENTINEL).exists(),
        "the trap script ran: something executed repo-controlled code"
    );
}

#[test]
fn replace_refs_are_off() {
    let scenario = replace_ref();
    let path = scenario.repo.path().to_path_buf();
    let original = scenario
        .repo
        .git(&["rev-parse", &format!("HEAD:{REPLACE_PATH}")]);

    let repo = open(&path);
    let (id, bytes) = repo
        .read_at(oid(&scenario.head), REPLACE_PATH, READ_CAP)
        .expect("read")
        .expect("present");
    assert_eq!(bytes, REPLACE_ORIGINAL);
    assert_eq!(id, oid(original.trim()));

    // The control: `isolated()` alone follows the replace ref.
    let plain = gix::open_opts(&path, gix::open::Options::isolated()).expect("plain open");
    let replaced = plain.find_object(id).expect("find");
    assert_ne!(
        replaced.data, REPLACE_ORIGINAL,
        "the fixture has no effective replace ref, so the test proves nothing"
    );
}

/// A bare repository has no work tree and no `.git` entry: `HEAD`, `objects`
/// and `refs` sit at the top. `Repo::open` reads it like any other (#30), and
/// so do the model and the conservation check.
#[test]
fn a_bare_repository_opens_and_reads() {
    let s = bare();
    let path = s.repo.path();
    assert!(
        path.join("HEAD").is_file() && path.join("objects").is_dir() && !path.join(".git").exists(),
        "the fixture is not a bare repository: {path:?}"
    );

    let repo = open(path);
    let base = repo.resolve_commit(&s.base).expect("resolve base");
    let head = repo.resolve_commit(&s.head).expect("resolve head");
    assert_eq!(head, oid(&s.head));
    assert_eq!(repo.resolve_commit("HEAD").expect("HEAD"), head);
    assert_eq!(repo.merge_base(base, head).expect("merge base"), base);
    let (_, bytes) = repo
        .read_at(head, BASIC_PATH, READ_CAP)
        .expect("read")
        .expect("present");
    assert_eq!(bytes, BASIC_HEAD_BYTES);

    let opts = Options::default();
    let model = build_model(path, &s.base, &s.head, None, &opts).expect("model");
    assert!(!model.hunks.is_empty());
    check_conservation(path, &model, &opts).expect("conserves");
}

/// A repository owned by another user opens with reduced trust. A second user
/// cannot be made in a test, so the trust is forced on the same options that
/// `Repo::open` uses (`hardened_options`): gix 0.91's `with_enforced_trust`.
/// Every repo-local value stays hidden at reduced trust (#30).
///
/// Limit of this test: at reduced trust gix's own default filter also hides
/// repo-local sections, so removing ours would not fail it here. The full-trust
/// test above (`repo_local_config_is_filtered`) is the one that bites on our
/// filter. This one guards against reduced trust opening a hole of its own.
#[test]
fn reduced_trust_keeps_the_config_filter() {
    let scenario = config_trap();
    let path = scenario.repo.path();
    let reduced = gix::sec::Trust::Reduced;

    let hardened =
        gix::open_opts(path, hardened_options().with_enforced_trust(reduced)).expect("open");
    assert_eq!(
        hardened.git_dir_trust(),
        reduced,
        "the trust was not forced"
    );
    let snap = hardened.config_snapshot();
    for key in TRAP_KEYS {
        let mut reject = reject_repo_local;
        let value = snap.plumbing().string_filter(*key, &mut reject);
        assert!(value.is_none(), "{key} leaked at reduced trust: {value:?}");
    }
    assert!(
        matches!(snap.trusted_program("core.editor"), Ok(None)),
        "gix would trust the editor at reduced trust"
    );

    // The control: the same trust and options with a filter that accepts every
    // section sees the keys, so the fixture holds the traps and our filter is
    // what hides them.
    let open_all = hardened_options()
        .filter_config_section(|_| true)
        .with_enforced_trust(reduced);
    let all = gix::open_opts(path, open_all).expect("open without the filter");
    let snap = all.config_snapshot();
    for key in TRAP_KEYS {
        assert!(
            snap.string(*key).is_some(),
            "{key} is not in the trap config, so the test above proves nothing"
        );
    }
    assert!(
        !path.join(TRAP_SENTINEL).exists(),
        "the trap script ran: something executed repo-controlled code"
    );
}

/// A blob of 17 MiB that compresses to a few KiB, committed to a fresh repo.
/// Returns the repo and the blob's hex id. gix's reduced-trust limit is 16 MiB.
fn repo_with_17_mib_blob() -> (RepoBuilder, String, u64) {
    let size: u64 = 17 << 20;
    let mut bytes = vec![b'a'; usize::try_from(size).unwrap() - 1];
    bytes.push(b'\n');
    let mut repo = RepoBuilder::new();
    repo.write("big.txt", &bytes);
    repo.commit("big blob");
    let hex = repo.git(&["rev-parse", "HEAD:big.txt"]).trim().to_owned();
    (repo, hex, size)
}

/// At reduced trust gix limits every object allocation to 16 MiB (#45). That
/// is deliberate and stays: `max_blob_bytes` bounds blob reads from the object
/// header, but nothing of ours bounds a commit or a tree, so gix's limit is
/// the only defense for those in a repository owned by another user. Turning
/// it off (`gitoxide.objects.allocLimitIfReducedTrust=0`) was tried and
/// dropped. The price: a raised `max_blob_bytes` cannot read a blob over 16 MiB
/// at reduced trust. It fails with a bounded `Error::Git`, with no big
/// allocation and no panic. Known and accepted. No CLI flag raises the cap.
#[test]
fn reduced_trust_keeps_gix_allocation_limit_for_big_objects() {
    let (repo, hex, size) = repo_with_17_mib_blob();
    let reduced = Repo::open_enforcing_trust(repo.path(), gix::sec::Trust::Reduced).expect("open");
    // Not `expect_err`: on success its message would print the whole blob.
    match reduced.read_blob_capped(&hex, size) {
        Err(Error::Git(message)) => assert!(message.len() < 2048, "unbounded: {message}"),
        Err(other) => panic!("expected Error::Git, got {other:?}"),
        Ok(bytes) => panic!(
            "gix's reduced-trust limit was lifted: read {} bytes, and trees and commits \
             would be unbounded too",
            bytes.len()
        ),
    }
    // Control: the same blob at full trust reads, so the fixture is sound and
    // the refusal above comes from the trust level and nothing else.
    let full = Repo::open_enforcing_trust(repo.path(), gix::sec::Trust::Full).expect("open");
    assert_eq!(
        u64::try_from(full.read_blob_capped(&hex, size).unwrap().len()).unwrap(),
        size
    );
}

/// A normal-size blob still reads at reduced trust.
#[test]
fn reduced_trust_reads_a_small_blob() {
    let scenario = annotated_tag();
    let hex = scenario.repo.git(&["rev-parse", "HEAD:dir/b.txt"]);
    let reduced =
        Repo::open_enforcing_trust(scenario.repo.path(), gix::sec::Trust::Reduced).expect("open");
    assert_eq!(
        reduced.read_blob_capped(hex.trim(), READ_CAP).unwrap(),
        b"two\n"
    );
}

/// Our cap bounds a read at every trust level.
#[test]
fn reduced_trust_still_refuses_a_blob_over_our_cap() {
    let (repo, hex, size) = repo_with_17_mib_blob();
    for trust in [gix::sec::Trust::Reduced, gix::sec::Trust::Full] {
        let opened = Repo::open_enforcing_trust(repo.path(), trust).expect("open");
        let e = opened.read_blob_capped(&hex, size - 1).unwrap_err();
        assert!(
            matches!(&e, Error::Git(m) if m.contains("over the cap")),
            "{trust:?}: {e:?}"
        );
    }
}

#[test]
fn alternates_refused() {
    let scenario = with_alternates();
    match Repo::open(scenario.repo.path()) {
        Err(Error::Usage(msg)) => assert!(msg.contains("alternates"), "{msg}"),
        other => panic!("expected a usage error naming alternates, got {other:?}"),
    }
}

#[test]
fn shallow_refused() {
    let scenario = shallow();
    match Repo::open(scenario.repo.path()) {
        Err(Error::Usage(msg)) => assert!(msg.contains("shallow"), "{msg}"),
        other => panic!("expected a usage error naming shallow, got {other:?}"),
    }
}

/// The repo-local filter may hide `extensions.objectFormat` and
/// `extensions.refStorage`. Either the right answer or an error is fine.
/// A wrong answer or a missing file is not.
#[test]
fn sha256_and_reftable_never_misread() {
    for (name, scenario) in [("sha256", sha256()), ("reftable", reftable())] {
        let repo = match Repo::open(scenario.repo.path()) {
            Ok(repo) => repo,
            Err(e) => {
                eprintln!("{name}: open refused: {e}");
                continue;
            }
        };
        let head = match repo.resolve_commit("HEAD") {
            Ok(head) => head,
            Err(e) => {
                eprintln!("{name}: HEAD refused: {e}");
                continue;
            }
        };
        assert_eq!(
            head,
            oid(&scenario.head),
            "{name}: HEAD is the wrong commit"
        );
        match repo.read_at(head, BASIC_PATH, READ_CAP) {
            Ok(Some((_, bytes))) => {
                assert_eq!(bytes, BASIC_HEAD_BYTES, "{name}: wrong bytes");
                eprintln!("{name}: read correctly");
            }
            Ok(None) => panic!("{name}: a file that exists was reported missing"),
            Err(e) => eprintln!("{name}: read refused: {e}"),
        }
    }
}

#[test]
fn grafts_refused() {
    let scenario = with_grafts();
    match Repo::open(scenario.repo.path()) {
        Err(Error::Usage(msg)) => assert!(msg.contains("grafts"), "{msg}"),
        other => panic!("expected a usage error naming grafts, got {other:?}"),
    }
}

#[test]
fn reftable_refused() {
    let scenario = reftable();
    match Repo::open(scenario.repo.path()) {
        Err(Error::Usage(msg)) => assert!(msg.contains("reftable"), "{msg}"),
        other => panic!("expected a usage error naming reftable, got {other:?}"),
    }
}

/// A linked worktree has a `.git` file, so the checks on `path/.git` do not
/// see its common dir. The check after the open does.
#[test]
fn linked_worktree_common_dir_is_checked() {
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", b"one\n");
    let commit = repo.commit("first");
    repo.git(&["worktree", "add", "--quiet", "-b", "wtb", "wt", &commit]);
    let linked = repo.path().join("wt");
    assert!(linked.join(".git").is_file(), "not a linked worktree");
    open(&linked);

    let common = repo.path().join(".git");
    for (file, content, word) in [
        ("shallow", format!("{commit}\n"), "shallow"),
        (
            "objects/info/alternates",
            format!("{}\n", repo.path().join("donor").display()),
            "alternates",
        ),
        ("info/grafts", format!("{commit}\n"), "grafts"),
    ] {
        std::fs::create_dir_all(repo.path().join("donor")).unwrap();
        let path = common.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        match Repo::open(&linked) {
            Err(Error::Usage(msg)) => assert!(msg.contains(word), "{msg}"),
            other => panic!("{word}: expected a usage error, got {other:?}"),
        }
        std::fs::remove_file(&path).unwrap();
    }
    open(&linked);
}

/// Cached ancestry in the repository must not decide results: a commit-graph
/// file that lies about the parents would otherwise move the merge base.
#[test]
fn commit_graph_is_ignored() {
    let scenario = lying_commit_graph();
    let path = scenario.repo.path();
    let repo = open(path);
    let main_tip = repo.resolve_commit(&scenario.base).unwrap();
    let feature_tip = repo.resolve_commit(&scenario.head).unwrap();
    let fork = repo.resolve_commit("fork").unwrap();
    assert_eq!(repo.merge_base(main_tip, feature_tip).unwrap(), fork);

    // The control: `isolated()` alone trusts the cache and gets it wrong.
    let plain = gix::open_opts(path, gix::open::Options::isolated()).expect("plain open");
    let trusting = plain
        .merge_base(main_tip, feature_tip)
        .expect("merge base")
        .expect("some base")
        .detach();
    assert_ne!(
        trusting, fork,
        "the commit-graph does not lie, so the test proves nothing"
    );
}

// ---- revisions ----

#[test]
fn option_like_revisions_rejected() {
    let scenario = annotated_tag();
    let repo = open(scenario.repo.path());
    for spec in ["-h", "--upload-pack=x", "-", "--", "-1"] {
        match repo.resolve_commit(spec) {
            Err(Error::Usage(_)) => {}
            other => panic!("{spec:?}: expected a usage error, got {other:?}"),
        }
    }
}

#[test]
fn unresolvable_and_non_commit_specs_are_usage_errors() {
    let scenario = annotated_tag();
    let repo = open(scenario.repo.path());
    for spec in ["", "no-such-ref", "HEAD:a.txt", "HEAD^{tree}", "HEAD..v1"] {
        match repo.resolve_commit(spec) {
            Err(Error::Usage(_)) => {}
            other => panic!("{spec:?}: expected a usage error, got {other:?}"),
        }
    }
}

#[test]
fn annotated_tag_peels_to_commit() {
    let scenario = annotated_tag();
    // The tag is a tag object, not the commit.
    let tag_object = scenario.repo.git(&["rev-parse", "v1"]);
    assert_ne!(tag_object.trim(), scenario.head, "v1 is not annotated");

    let repo = open(scenario.repo.path());
    let id = repo.resolve_commit("v1").expect("resolve v1");
    assert_eq!(id, oid(&scenario.head));
    assert_eq!(
        repo.resolve_commit(&scenario.base).unwrap(),
        oid(&scenario.base)
    );
    assert_eq!(repo.resolve_commit("HEAD").unwrap(), oid(&scenario.head));
}

#[test]
fn merge_base_uses_fork_point() {
    let scenario = diverged();
    let repo = open(scenario.repo.path());
    let main_tip = repo.resolve_commit(&scenario.base).unwrap();
    let feature_tip = repo.resolve_commit(&scenario.head).unwrap();
    let fork = repo.resolve_commit("fork").unwrap();
    assert_ne!(fork, main_tip);
    assert_ne!(fork, feature_tip);
    assert_eq!(repo.merge_base(main_tip, feature_tip).unwrap(), fork);
    assert_eq!(repo.merge_base(feature_tip, main_tip).unwrap(), fork);
}

#[test]
fn unrelated_histories_error() {
    let scenario = unrelated();
    let repo = open(scenario.repo.path());
    let a = repo.resolve_commit(&scenario.base).unwrap();
    let b = repo.resolve_commit(&scenario.head).unwrap();
    match repo.merge_base(a, b) {
        Err(Error::Usage(msg)) => assert!(msg.contains("merge base"), "{msg}"),
        other => panic!("expected a usage error naming the merge base, got {other:?}"),
    }
}

// ---- reads ----

#[test]
fn read_at_returns_oid_and_bytes() {
    let scenario = annotated_tag();
    let blob = scenario.repo.git(&["rev-parse", "HEAD:dir/b.txt"]);
    let repo = open(scenario.repo.path());
    let head = oid(&scenario.head);
    let (id, bytes) = repo.read_at(head, "dir/b.txt", READ_CAP).unwrap().unwrap();
    assert_eq!(bytes, b"two\n");
    assert_eq!(id, oid(blob.trim()));
    // The same path at the base commit does not exist yet.
    assert!(
        repo.read_at(oid(&scenario.base), "dir/b.txt", READ_CAP)
            .unwrap()
            .is_none()
    );
}

#[test]
fn read_at_refuses_a_blob_over_the_cap() {
    let scenario = annotated_tag();
    let repo = open(scenario.repo.path());
    let head = oid(&scenario.head);
    // dir/b.txt is "two\n", 4 bytes: at the cap it reads, one under it does not.
    assert!(repo.read_at(head, "dir/b.txt", 4).unwrap().is_some());
    let err = repo.read_at(head, "dir/b.txt", 3).unwrap_err();
    assert!(matches!(err, Error::Git(_)), "{err:?}");
    assert!(err.to_string().contains("over the cap of 3"), "{err}");
}

#[test]
fn read_at_missing_is_none() {
    let scenario = annotated_tag();
    let repo = open(scenario.repo.path());
    let head = oid(&scenario.head);
    for path in [
        "nope.txt",
        "dir/nope.txt",
        "nope/b.txt",
        "a.txt/inside",
        "a.txt/",
        "dir/b.txt/",
        "",
        ".",
        "..",
        "../a.txt",
        "dir//b.txt",
        "/a.txt",
    ] {
        assert!(
            matches!(repo.read_at(head, path, READ_CAP), Ok(None)),
            "{path:?} should read as missing"
        );
    }
}

/// A directory, a symlink and a submodule at a path are present but are not
/// files. They must not read as missing (a config path would be skipped
/// silently) and must not be followed or looked up in the object store.
#[test]
fn read_at_non_files_are_usage_errors() {
    let mut repo = RepoBuilder::new();
    repo.write("dir/inner.txt", b"x\n");
    repo.symlink("link", "dir/inner.txt");
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        "160000,1111111111111111111111111111111111111111,sub",
    ]);
    repo.write("plain.txt", b"plain\n");
    // Not `add --all`: it would drop the gitlink, which has no directory.
    repo.git(&["add", "dir", "link", "plain.txt"]);
    repo.git(&["commit", "--quiet", "-m", "special entries"]);
    let head = oid(repo.git(&["rev-parse", "HEAD"]).trim());

    let opened = open(repo.path());
    for path in ["dir", "link", "sub"] {
        match opened.read_at(head, path, READ_CAP) {
            Err(Error::Usage(_)) => {}
            other => panic!("{path:?}: expected a usage error, got {other:?}"),
        }
    }
    let (_, bytes) = opened
        .read_at(head, "plain.txt", READ_CAP)
        .unwrap()
        .unwrap();
    assert_eq!(bytes, b"plain\n");
}

/// `find_file` tells a file, a missing path and a non-file apart, and a path
/// through a symlink or a gitlink is missing, never an error and never followed.
#[test]
fn find_file_tells_the_kinds_apart() {
    let mut repo = RepoBuilder::new();
    repo.write("dir/inner.txt", b"x\n");
    repo.symlink("link", "dir");
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        "160000,1111111111111111111111111111111111111111,sub",
    ]);
    repo.write("plain.txt", b"plain\n");
    repo.git(&["add", "dir", "link", "plain.txt"]);
    repo.git(&["commit", "--quiet", "-m", "special entries"]);
    let head = oid(repo.git(&["rev-parse", "HEAD"]).trim());
    let plain = oid(repo.git(&["rev-parse", "HEAD:plain.txt"]).trim());

    let opened = open(repo.path());
    assert_eq!(
        opened.find_file(head, "plain.txt").unwrap(),
        Found::File(plain)
    );
    assert!(matches!(
        opened.find_file(head, "dir/inner.txt").unwrap(),
        Found::File(_)
    ));
    assert_eq!(opened.find_file(head, "nope").unwrap(), Found::Missing);
    assert_eq!(
        opened.find_file(head, "dir").unwrap(),
        Found::NotAFile("a directory")
    );
    assert_eq!(
        opened.find_file(head, "link").unwrap(),
        Found::NotAFile("a symlink")
    );
    assert_eq!(
        opened.find_file(head, "sub").unwrap(),
        Found::NotAFile("a submodule")
    );
    // Through a symlink, a submodule or a file: nothing is followed or looked up.
    for path in ["link/inner.txt", "sub/anything", "plain.txt/inside"] {
        assert_eq!(
            opened.find_file(head, path).unwrap(),
            Found::Missing,
            "{path:?}"
        );
    }
}

#[test]
fn blob_size_and_read_blob_agree_with_the_bytes() {
    let scenario = annotated_tag();
    let blob = oid(scenario.repo.git(&["rev-parse", "HEAD:dir/b.txt"]).trim());
    let repo = open(scenario.repo.path());
    assert_eq!(repo.blob_size(blob).unwrap(), 4);
    assert_eq!(repo.read_blob(blob).unwrap(), b"two\n");
    // An id that is not in the store is a git error, not a panic.
    let absent = oid("2222222222222222222222222222222222222222");
    assert!(matches!(repo.blob_size(absent), Err(Error::Git(_))));
    assert!(matches!(repo.read_blob(absent), Err(Error::Git(_))));
}

#[test]
fn read_blob_capped_reads_by_hex_within_the_cap() {
    let scenario = annotated_tag();
    let hex = scenario.repo.git(&["rev-parse", "HEAD:dir/b.txt"]);
    let hex = hex.trim();
    let repo = open(scenario.repo.path());
    // The blob is 4 bytes: exactly the cap is allowed, one less is not.
    assert_eq!(repo.read_blob_capped(hex, 4).unwrap(), b"two\n");
    let over = repo.read_blob_capped(hex, 3).unwrap_err();
    assert!(matches!(over, Error::Git(_)), "{over:?}");
    assert!(message(over).contains("cap"), "the message names the cap");
}

#[test]
fn read_blob_capped_rejects_anything_but_a_full_lowercase_id() {
    let scenario = annotated_tag();
    let hex = scenario.repo.git(&["rev-parse", "HEAD:dir/b.txt"]);
    let hex = hex.trim();
    let repo = open(scenario.repo.path());
    let upper = hex.to_uppercase();
    let short = &hex[..12];
    let spec = "HEAD:dir/b.txt";
    for bad in [upper.as_str(), short, spec, "", HOSTILE] {
        let e = repo.read_blob_capped(bad, 1000).unwrap_err();
        assert!(matches!(e, Error::Usage(_)), "{bad:?} gave {e:?}");
        assert_clean("malformed id", &message(e));
    }
    // A well-formed id that is not in the store, and one that is not a blob.
    let absent = "2222222222222222222222222222222222222222";
    assert!(matches!(
        repo.read_blob_capped(absent, 1000),
        Err(Error::Git(_))
    ));
    let commit = scenario.head.clone();
    assert!(matches!(
        repo.read_blob_capped(&commit, 1000),
        Err(Error::Git(_))
    ));
    let tree = scenario.repo.git(&["rev-parse", "HEAD^{tree}"]);
    let e = repo.read_blob_capped(tree.trim(), 1000).unwrap_err();
    assert!(matches!(e, Error::Git(_)), "{e:?}");
    assert!(message(e).contains("not a blob"));
    // A 64-digit id is the wrong length for this (SHA-1) repository.
    let long = "a".repeat(64);
    assert!(matches!(
        repo.read_blob_capped(&long, 1000),
        Err(Error::Usage(_))
    ));
}

/// A tree entry with a directory mode that names a blob is not a directory.
/// gix's `into_tree` panics on it, so the walk must check the kind: no panic,
/// and an `Error::Git` that says what the entry names. (Until R34's review it
/// was `Found::Missing`, "no file", which let the config read fall back to the
/// built-in rules without a word, so a lie on the way to the file is an error
/// now.)
#[test]
fn a_directory_entry_that_names_a_blob_is_not_entered() {
    let s = hostile_tree();
    let repo = open(s.repo.path());
    let base = oid(&s.base);
    let through = format!("{HOSTILE_DIR_ENTRY}/config.toml");
    for err in [
        repo.find_file(base, &through).unwrap_err(),
        repo.read_at(base, &through, READ_CAP).unwrap_err(),
    ] {
        let msg = message(err);
        assert_clean("lying directory", &msg);
        assert!(msg.contains("names a blob, not a tree"), "{msg}");
    }
    // The entry itself is a directory by its mode, and is not read. (Only a
    // component that the path goes through is checked: the last one is what the
    // caller asked about.)
    assert_eq!(
        repo.find_file(base, HOSTILE_DIR_ENTRY).unwrap(),
        Found::NotAFile("a directory")
    );
}

/// An entry with a file mode that names a tree: `find_file` goes by mode, and
/// the byte reads check the object kind, so a tree or a commit is never read
/// as file text.
#[test]
fn blob_reads_check_the_object_kind() {
    let s = hostile_tree();
    let repo = open(s.repo.path());
    let base = oid(&s.base);
    let Found::File(tree_id) = repo.find_file(base, HOSTILE_FILE_ENTRY).unwrap() else {
        panic!("a file-mode entry is a file by its mode");
    };
    for id in [tree_id, base] {
        for msg in [
            message(repo.blob_size(id).unwrap_err()),
            message(repo.read_blob(id).unwrap_err()),
        ] {
            assert_clean("kind check", &msg);
            assert!(msg.contains("blob"), "{msg}");
        }
        assert!(matches!(repo.blob_size(id), Err(Error::Git(_))));
        assert!(matches!(repo.read_blob(id), Err(Error::Git(_))));
    }
}

// ---- error text ----

/// An escape sequence, a bidi override and a newline.
const HOSTILE: &str = "x\u{1b}[31m\u{202e}y\nz";

fn assert_clean(what: &str, msg: &str) {
    assert!(
        !msg.chars()
            .any(|c| c < ' ' || c == '\u{7f}' || c == '\u{202e}'),
        "{what}: raw control or bidi character in {msg:?}"
    );
}

fn message(e: Error) -> String {
    match e {
        Error::Usage(m) | Error::Git(m) | Error::Conservation(m) => m,
    }
}

#[test]
fn error_messages_carry_no_raw_repository_bytes() {
    let scenario = annotated_tag();
    let repo = open(scenario.repo.path());

    // A hostile revision.
    let msg = message(repo.resolve_commit(HOSTILE).unwrap_err());
    assert_clean("revision", &msg);

    // A hostile path that does not open (the open path and `Error::Git`).
    let msg = message(Repo::open(&scenario.repo.path().join(HOSTILE)).unwrap_err());
    assert_clean("open", &msg);

    // A hostile directory name that read_at reports.
    let mut hostile = RepoBuilder::new();
    let name = format!("dir{HOSTILE}");
    hostile.write(format!("{name}/inner.txt"), b"x\n");
    let head = oid(&hostile.commit("hostile"));
    let opened = open(hostile.path());
    let msg = message(opened.read_at(head, &name, READ_CAP).unwrap_err());
    assert_clean("read_at", &msg);
}

#[test]
fn long_revision_is_not_echoed_in_full() {
    let scenario = annotated_tag();
    let repo = open(scenario.repo.path());
    let spec = "a".repeat(200_000);
    let msg = message(repo.resolve_commit(&spec).unwrap_err());
    assert!(msg.len() < 2_000, "{} bytes", msg.len());
    let msg = message(repo.resolve_commit(&format!("-{spec}")).unwrap_err());
    assert!(msg.len() < 2_000, "{} bytes", msg.len());
}

/// The file-existence checks name a path in their error. The path here has an
/// escape sequence, a bidi override and a newline, and `.git/objects/info` is a
/// plain file, so inspecting `info/alternates` fails with ENOTDIR.
#[test]
fn inspect_error_carries_no_raw_repository_bytes() {
    let scenario = annotated_tag();
    let dir = scenario.repo.path().join(format!("r{HOSTILE}"));
    std::fs::create_dir_all(dir.join(".git/objects")).unwrap();
    std::fs::write(dir.join(".git/objects/info"), b"not a directory\n").unwrap();

    match Repo::open(&dir) {
        Err(Error::Git(msg)) => {
            assert!(msg.contains("cannot inspect"), "{msg}");
            assert_clean("inspect", &msg);
        }
        other => panic!("expected a git error from the inspection, got {other:?}"),
    }
}
