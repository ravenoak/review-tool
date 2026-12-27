//! Scenarios for `governs` edges (M1.5a, R72). Builders only: the tests that use
//! them live in `review-core`. Every name here is invented.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use super::hostile::{commit_tree, literal_tree};
use super::{GITLINK_OID, hash_blob};
use crate::{RepoBuilder, Scenario};

/// What a path holds in a tree built by `tree_scenario`.
#[derive(Debug, Clone, Copy)]
pub enum TreeEnt<'a> {
    /// A regular file with these bytes (mode 100644).
    File(&'a [u8]),
    /// An executable file with these bytes (mode 100755).
    Exec(&'a [u8]),
    /// A symlink to this target (mode 120000).
    Symlink(&'a str),
    /// A submodule (mode 160000) whose commit no object store holds.
    Gitlink,
}

/// Entries to put in the index in one git call each: a path list can be long,
/// and a command line has a limit.
const BATCH: usize = 32;

/// Stages `entries` with plumbing: no work tree file is needed, and a path may
/// be any bytes except NUL, or longer than a file system allows.
fn stage(
    repo: &mut RepoBuilder,
    entries: &[(&[u8], TreeEnt)],
    blobs: &mut BTreeMap<Vec<u8>, String>,
) {
    let mut specs: Vec<Vec<u8>> = Vec::new();
    for (path, ent) in entries {
        let (mode, oid) = match ent {
            TreeEnt::File(bytes) => ("100644", blob(repo, blobs, bytes)),
            TreeEnt::Exec(bytes) => ("100755", blob(repo, blobs, bytes)),
            TreeEnt::Symlink(target) => ("120000", blob(repo, blobs, target.as_bytes())),
            TreeEnt::Gitlink => ("160000", GITLINK_OID.to_owned()),
        };
        let mut spec = format!("{mode},{oid},").into_bytes();
        spec.extend_from_slice(path);
        specs.push(spec);
    }
    for chunk in specs.chunks(BATCH) {
        let mut args: Vec<&OsStr> = vec![OsStr::new("update-index"), OsStr::new("--add")];
        for spec in chunk {
            args.push(OsStr::new("--cacheinfo"));
            args.push(OsStr::from_bytes(spec));
        }
        repo.git(&args);
    }
}

fn blob(repo: &mut RepoBuilder, blobs: &mut BTreeMap<Vec<u8>, String>, bytes: &[u8]) -> String {
    if let Some(oid) = blobs.get(bytes) {
        return oid.clone();
    }
    let oid = hash_blob(repo, bytes);
    blobs.insert(bytes.to_vec(), oid.clone());
    oid
}

fn commit_staged(repo: &mut RepoBuilder, msg: &str) -> String {
    super::commit_index(repo, msg)
}

/// Two commits made with plumbing, from lists of `(path bytes, entry)`.
/// `base` holds `base` entries. `head` is `base` with the edits applied: an
/// entry of `Some` sets the path, `None` removes it. A path may hold any bytes
/// but NUL and `/` at the ends, and may be very deep.
///
/// Git-safe: the trees are ordinary ones (no run of a program of the reviewed
/// repository). A symlink or a gitlink in it is data only.
pub fn tree_scenario(base: &[(&[u8], TreeEnt)], head: &[(&[u8], Option<TreeEnt>)]) -> Scenario {
    let mut repo = RepoBuilder::new();
    // Names that differ only in case are different entries here, even on a
    // case-insensitive file system.
    repo.git(&["config", "core.ignorecase", "false"]);
    let mut blobs = BTreeMap::new();
    stage(&mut repo, base, &mut blobs);
    let base_id = commit_staged(&mut repo, "base");
    let removed: Vec<&[u8]> = head
        .iter()
        .filter(|(_, e)| e.is_none())
        .map(|(p, _)| *p)
        .collect();
    for chunk in removed.chunks(BATCH) {
        let mut args: Vec<&OsStr> = vec![
            OsStr::new("update-index"),
            OsStr::new("--force-remove"),
            OsStr::new("--"),
        ];
        args.extend(chunk.iter().map(|p| OsStr::from_bytes(p)));
        repo.git(&args);
    }
    let sets: Vec<(&[u8], TreeEnt)> = head
        .iter()
        .filter_map(|(p, e)| e.map(|e| (*p, e)))
        .collect();
    stage(&mut repo, &sets, &mut blobs);
    let head_id = commit_staged(&mut repo, "head");
    Scenario {
        repo,
        base: base_id,
        head: head_id,
    }
}

/// The directory that `wide_directory` fills.
pub const WIDE_DIR: &str = "big";
/// The file in it that changes between `base` and `head`.
pub const WIDE_CHANGED: &str = "big/changed.txt";

/// `big/` holds `total` entries in both commits, and only `big/changed.txt`
/// (the first entry) changes. A `CLAUDE.md` is the entry at index `last` and an
/// `AGENTS.md` the entry at index `last + 1`, so a scan that stops after
/// `last + 1` entries sees the first and misses the second. The other entries
/// are one blob. The tree is written with `hash-object --literally`, in the
/// order described (not git's order), in one object.
///
/// Not git-safe, like the other hand-written trees (R17b): exported by name
/// only. It runs no program, and git is not called after the last write.
pub fn wide_directory(total: usize, last: usize) -> Scenario {
    assert!(last >= 1 && last + 1 < total, "the doc names must fit");
    let mut repo = RepoBuilder::new();
    let filler = hash_blob(&mut repo, b"filler\n");
    let one = hash_blob(&mut repo, b"one\n");
    let two = hash_blob(&mut repo, b"two\n");
    let doc = hash_blob(&mut repo, b"rules\n");
    let wide = |repo: &mut RepoBuilder, changed: &str| {
        let names: Vec<String> = (0..total)
            .map(|i| match i {
                0 => "changed.txt".to_owned(),
                i if i == last => "CLAUDE.md".to_owned(),
                i if i == last + 1 => "AGENTS.md".to_owned(),
                i => format!("f{i:06}"),
            })
            .collect();
        let entries: Vec<(&str, &str, &str)> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let id = match i {
                    0 => changed,
                    i if i == last || i == last + 1 => &doc,
                    _ => &filler,
                };
                ("100644", name.as_str(), id)
            })
            .collect();
        let dir = literal_tree(repo, &entries);
        literal_tree(repo, &[("40000", WIDE_DIR, &dir)])
    };
    let before = wide(&mut repo, &one);
    let after = wide(&mut repo, &two);
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}

/// A root tree whose entries are not in git's order: `zz.txt`, `src`,
/// `CLAUDE.md`, `AGENTS.md`. `src/code.rs` changes. Both docs govern it.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn unsorted_tree() -> Scenario {
    let mut repo = RepoBuilder::new();
    let tail = hash_blob(&mut repo, b"tail\n");
    let one = hash_blob(&mut repo, b"fn one() {}\n");
    let two = hash_blob(&mut repo, b"fn one() {}\nfn two() {}\n");
    let doc = hash_blob(&mut repo, b"rules\n");
    let root = |repo: &mut RepoBuilder, code: &str| {
        let src = literal_tree(repo, &[("100644", "code.rs", code)]);
        literal_tree(
            repo,
            &[
                ("100644", "zz.txt", &tail),
                ("40000", "src", &src),
                ("100644", "CLAUDE.md", &doc),
                ("100644", "AGENTS.md", &doc),
            ],
        )
    };
    let before = root(&mut repo, &one);
    let after = root(&mut repo, &two);
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}

/// Which name `duplicate_names` writes twice in a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    /// `AGENTS.md` at the root: two blobs.
    Doc,
    /// `src`, the directory of the changed file: two trees.
    Dir,
    /// `docs/STYLE.md`, the doc a `[[governs]]` entry names: two blobs.
    Named,
}

/// The config of `duplicate_names(Repeat::Named)`.
const DUPLICATE_NAMES_CONFIG: &[u8] =
    b"version = 1\n[[governs]]\ndoc = \"docs/STYLE.md\"\npaths = [\"src/**\"]\n";

/// A tree object that names one entry twice, in both commits (`hash-object
/// --literally` keeps what git would refuse as a duplicate entry). `src/code.rs`
/// changes by a comment. Which name is repeated, with two different objects, is
/// `which`.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn duplicate_names(which: Repeat) -> Scenario {
    let mut repo = RepoBuilder::new();
    // Comments only: the change names no symbol, so no scan of `uses` runs.
    let one = hash_blob(&mut repo, b"// one\n");
    let two = hash_blob(&mut repo, b"// one\n// two\n");
    let rules = [
        hash_blob(&mut repo, b"rules one\n"),
        hash_blob(&mut repo, b"rules two\n"),
    ];
    let config = hash_blob(&mut repo, DUPLICATE_NAMES_CONFIG);
    let root = |repo: &mut RepoBuilder, code: &str| {
        let src = literal_tree(repo, &[("100644", "code.rs", code)]);
        let other = literal_tree(repo, &[("100644", "code.rs", &one)]);
        let rules_dir = literal_tree(repo, &[("100644", "config.toml", &config)]);
        let docs = literal_tree(
            repo,
            &[
                ("100644", "STYLE.md", &rules[0]),
                ("100644", "STYLE.md", &rules[1]),
            ],
        );
        let mut entries: Vec<(&str, &str, &str)> = Vec::new();
        match which {
            Repeat::Doc => {
                entries.push(("100644", "AGENTS.md", &rules[0]));
                entries.push(("100644", "AGENTS.md", &rules[1]));
                entries.push(("40000", "src", &src));
            }
            Repeat::Dir => {
                entries.push(("40000", "src", &src));
                entries.push(("40000", "src", &other));
            }
            Repeat::Named => {
                entries.push(("40000", ".review-tool", &rules_dir));
                entries.push(("40000", "docs", &docs));
                entries.push(("40000", "src", &src));
            }
        }
        literal_tree(repo, &entries)
    };
    let before = root(&mut repo, &one);
    let after = root(&mut repo, &two);
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}

/// Which entry of the rules tree of `lying_rules` lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lie {
    /// `src` has a directory mode and names a blob.
    Directory,
    /// `AGENTS.md` has a file mode and names a tree.
    Doc,
}

/// The config in the rules tree of `lying_rules`: one `[[governs]]` doc behind
/// the lying directory, and one that is fine.
pub const LYING_RULES_CONFIG: &[u8] = b"version = 1\n\
[[governs]]\ndoc = \"src/STYLE.md\"\npaths = [\"**/*.txt\"]\n\
[[governs]]\ndoc = \"docs/STYLE.md\"\npaths = [\"**/*.txt\"]\n";

/// An ordinary `base` and `head` that change `src/a.txt` and `ok/b.txt`, and a
/// third commit, the rules commit (returned), whose tree has one entry that
/// lies (R34). Its tree holds `AGENTS.md`, `ok/CLAUDE.md`, `docs/STYLE.md` and
/// the config `LYING_RULES_CONFIG`; for `Lie::Directory` the entry `src` names a
/// blob, and for `Lie::Doc` `AGENTS.md` names a tree and `CLAUDE.md` is a
/// doc at the root.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn lying_rules(lie: Lie) -> (Scenario, String) {
    let mut repo = RepoBuilder::new();
    repo.write("src/a.txt", b"one\n");
    repo.write("ok/b.txt", b"one\n");
    let base = repo.commit("base");
    repo.write("src/a.txt", b"one\ntwo\n");
    repo.write("ok/b.txt", b"one\ntwo\n");
    let head = repo.commit("head");
    let doc = hash_blob(&mut repo, b"rules\n");
    let config = hash_blob(&mut repo, LYING_RULES_CONFIG);
    let empty = literal_tree(&mut repo, &[]);
    let rules_dir = literal_tree(&mut repo, &[("100644", "config.toml", &config)]);
    let ok = literal_tree(&mut repo, &[("100644", "CLAUDE.md", &doc)]);
    let docs = literal_tree(&mut repo, &[("100644", "STYLE.md", &doc)]);
    let root = match lie {
        Lie::Directory => literal_tree(
            &mut repo,
            &[
                ("40000", ".review-tool", &rules_dir),
                ("100644", "AGENTS.md", &doc),
                ("40000", "docs", &docs),
                ("40000", "ok", &ok),
                ("40000", "src", &doc),
            ],
        ),
        Lie::Doc => literal_tree(
            &mut repo,
            &[
                ("40000", ".review-tool", &rules_dir),
                ("100644", "AGENTS.md", &empty),
                ("100644", "CLAUDE.md", &doc),
                ("40000", "docs", &docs),
                ("40000", "ok", &ok),
            ],
        ),
    };
    let rules = commit_tree(&mut repo, &root, None, "rules");
    (Scenario { repo, base, head }, rules)
}

/// A tree object whose bytes do not decode: one entry with a mode and a name
/// and no NUL and no id (`hash-object --literally` stores it as is).
fn garbage_tree(repo: &mut RepoBuilder) -> String {
    repo.write("scratch.tree", b"100644 broken-no-nul");
    let tree = repo
        .git(&[
            "hash-object",
            "-t",
            "tree",
            "--literally",
            "-w",
            "scratch.tree",
        ])
        .trim()
        .to_owned();
    repo.remove("scratch.tree");
    tree
}

/// The root tree of `corrupt_rules` and `corrupt_base`: `AGENTS.md`, `ok/CLAUDE.md`
/// and `src`, which names a tree object that does not decode.
fn corrupt_root(repo: &mut RepoBuilder) -> String {
    let doc = hash_blob(repo, b"rules\n");
    let ok = literal_tree(repo, &[("100644", "CLAUDE.md", &doc)]);
    let bad = garbage_tree(repo);
    literal_tree(
        repo,
        &[
            ("100644", "AGENTS.md", &doc),
            ("40000", "ok", &ok),
            ("40000", "src", &bad),
        ],
    )
}

/// Two ordinary commits that change `src/a.txt` and `ok/b.txt`, a base `fork`
/// before them, and the head.
fn corrupt_range(repo: &mut RepoBuilder) -> (String, String) {
    repo.write("src/a.txt", b"one\n");
    repo.write("ok/b.txt", b"one\n");
    let fork = repo.commit("fork");
    repo.write("src/a.txt", b"one\ntwo\n");
    repo.write("ok/b.txt", b"one\ntwo\n");
    let head = repo.commit("head");
    (fork, head)
}

/// An ordinary `base` and `head` that change `src/a.txt` and `ok/b.txt`, and a
/// rules commit (returned) whose tree holds `AGENTS.md`, `ok/CLAUDE.md` and a
/// `src` that names a tree object that does not decode (R34, review F2). The
/// model must be built, with `bad_object`, and `ok/b.txt` keeps its docs.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn corrupt_rules() -> (Scenario, String) {
    let mut repo = RepoBuilder::new();
    let (base, head) = corrupt_range(&mut repo);
    let root = corrupt_root(&mut repo);
    let rules = commit_tree(&mut repo, &root, None, "rules");
    (Scenario { repo, base, head }, rules)
}

/// The same tree, in `base` itself: `base` is a child of the fork that `head`
/// also descends from, so the merge base is the fork, the diff never reads the
/// `base` tree, and the rules are the `base` tree (R41). The model is built
/// with no `--rules`.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn corrupt_base() -> Scenario {
    let mut repo = RepoBuilder::new();
    let (fork, head) = corrupt_range(&mut repo);
    let root = corrupt_root(&mut repo);
    let base = commit_tree(&mut repo, &root, Some(&fork), "base");
    Scenario { repo, base, head }
}

/// A root `AGENTS.md` and `n` directories `d000000`, `d000001`, ..., each with
/// one `f.txt` that changes between `base` and `head`. The directories of one
/// commit share one tree object, so the repository stays small however big `n`
/// is. Written with `hash-object --literally`, in the order a sorted tree has.
///
/// Not git-safe, like the other hand-written trees (R17b): exported by name
/// only. It runs no program, and git is not called after the last write.
pub fn many_directories(n: usize) -> Scenario {
    let mut repo = RepoBuilder::new();
    let doc = hash_blob(&mut repo, b"rules\n");
    let one = hash_blob(&mut repo, b"one\n");
    let two = hash_blob(&mut repo, b"two\n");
    let names: Vec<String> = (0..n).map(|i| format!("d{i:06}")).collect();
    let root = |repo: &mut RepoBuilder, content: &str| {
        let dir = literal_tree(repo, &[("100644", "f.txt", content)]);
        let mut entries: Vec<(&str, &str, &str)> = vec![("100644", "AGENTS.md", &doc)];
        entries.extend(
            names
                .iter()
                .map(|name| ("40000", name.as_str(), dir.as_str())),
        );
        literal_tree(repo, &entries)
    };
    let before = root(&mut repo, &one);
    let after = root(&mut repo, &two);
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}

/// What every directory of `shared_rules` maps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shared {
    /// One tree of this many entries: `AGENTS.md` first, then blobs `f000000`
    /// and up.
    Wide(usize),
    /// One tree object that does not decode.
    Garbage,
    /// One tree object of this many zero bytes (a loose object, which zlib packs
    /// small): it does not decode, and it is big.
    Zeros(usize),
}

/// An ordinary `base` and `head` that change `d000/x.txt` to `d{n-1}/x.txt`, and
/// a rules commit (returned) whose root names each directory `d000` and up and
/// maps all of them to ONE tree object, `shared` (a hostile rules commit, review
/// F5). The root of the rules tree holds no doc.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn shared_rules(n: usize, shared: Shared) -> (Scenario, String) {
    let mut repo = RepoBuilder::new();
    let names: Vec<String> = (0..n).map(|i| format!("d{i:03}")).collect();
    for name in &names {
        repo.write(format!("{name}/x.txt"), b"one\n");
    }
    let base = repo.commit("base");
    for name in &names {
        repo.write(format!("{name}/x.txt"), b"one\ntwo\n");
    }
    let head = repo.commit("head");
    let doc = hash_blob(&mut repo, b"rules\n");
    let tree = match shared {
        Shared::Garbage => garbage_tree(&mut repo),
        Shared::Zeros(bytes) => {
            repo.write("scratch.tree", &vec![0u8; bytes]);
            let tree = repo
                .git(&[
                    "hash-object",
                    "-t",
                    "tree",
                    "--literally",
                    "-w",
                    "scratch.tree",
                ])
                .trim()
                .to_owned();
            repo.remove("scratch.tree");
            tree
        }
        Shared::Wide(entries) => {
            let fillers: Vec<String> = (0..entries.saturating_sub(1))
                .map(|i| format!("f{i:06}"))
                .collect();
            let mut list: Vec<(&str, &str, &str)> = vec![("100644", "AGENTS.md", &doc)];
            list.extend(fillers.iter().map(|f| ("100644", f.as_str(), doc.as_str())));
            literal_tree(&mut repo, &list)
        }
    };
    let dirs: Vec<(&str, &str, &str)> = names
        .iter()
        .map(|name| ("40000", name.as_str(), tree.as_str()))
        .collect();
    let root = literal_tree(&mut repo, &dirs);
    let rules = commit_tree(&mut repo, &root, None, "rules");
    (Scenario { repo, base, head }, rules)
}

/// Like `shared_rules`, with `n` directories that each name their OWN tree
/// object, every one a tree that does not decode at its first entry (review G1:
/// they visit no entry, so a charge by entries alone is free). The trees differ
/// by one byte in the name.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn distinct_garbage_rules(n: usize) -> (Scenario, String) {
    let mut repo = RepoBuilder::new();
    let names: Vec<String> = (0..n).map(|i| format!("d{i:03}")).collect();
    for name in &names {
        repo.write(format!("{name}/x.txt"), b"one\n");
    }
    let base = repo.commit("base");
    for name in &names {
        repo.write(format!("{name}/x.txt"), b"one\ntwo\n");
    }
    let head = repo.commit("head");
    let trees: Vec<String> = (0..n)
        .map(|i| {
            repo.write("scratch.tree", format!("100644 broken-{i}").as_bytes());
            let tree = repo
                .git(&[
                    "hash-object",
                    "-t",
                    "tree",
                    "--literally",
                    "-w",
                    "scratch.tree",
                ])
                .trim()
                .to_owned();
            repo.remove("scratch.tree");
            tree
        })
        .collect();
    let dirs: Vec<(&str, &str, &str)> = names
        .iter()
        .zip(&trees)
        .map(|(name, tree)| ("40000", name.as_str(), tree.as_str()))
        .collect();
    let root = literal_tree(&mut repo, &dirs);
    let rules = commit_tree(&mut repo, &root, None, "rules");
    (Scenario { repo, base, head }, rules)
}
