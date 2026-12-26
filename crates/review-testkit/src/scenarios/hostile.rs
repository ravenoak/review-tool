//! Trees that no git client writes, made with `hash-object --literally`.

use super::{hash_blob, unhex};
use crate::{RepoBuilder, Scenario};

// ---- hostile tree (Task 6 fix round) ----

/// Name of the entry in `hostile_tree` that has a directory mode and names a
/// blob. It was `.review-tool` until a lying directory on the config path became
/// an error (R34): the registry needs a tree that builds a model, so the config
/// path no longer runs through it (`hostile_config_parent` has that tree).
pub const HOSTILE_DIR_ENTRY: &str = "fake_dir";
/// Name of the entry in `hostile_tree` that has a file mode and names a tree.
pub const HOSTILE_FILE_ENTRY: &str = "fake_blob";

/// A tree no git client writes, made with `hash-object --literally`:
/// `fake_dir` has mode 040000 and names a blob, and `fake_blob` has mode
/// 100644 and names a tree. `base` and `head` are two commits with this tree.
/// Reading the tree with an unchecked conversion (a gix `into_tree`) panics.
///
/// Not git-safe: git may refuse or misread such a tree, and a test must not
/// run system git on it (R17b). It runs no program. Every oid is resolved
/// here, and git is not called after the last write.
pub fn hostile_tree() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("code.txt", b"one\n");
    repo.write("payload", b"not a tree\n");
    repo.commit("seed");
    let blob = repo.git(&["rev-parse", "HEAD:payload"]).trim().to_owned();
    let code = repo.git(&["rev-parse", "HEAD:code.txt"]).trim().to_owned();
    let a_tree = repo.git(&["rev-parse", "HEAD^{tree}"]).trim().to_owned();

    // Entries in git's order: mode, space, name, NUL, raw id.
    let mut raw = Vec::new();
    for (mode, name, id) in [
        ("100644", "code.txt", &code),
        ("100644", HOSTILE_FILE_ENTRY, &a_tree),
        ("40000", HOSTILE_DIR_ENTRY, &blob),
    ] {
        raw.extend_from_slice(format!("{mode} {name}\0").as_bytes());
        raw.extend(unhex(id).expect("an object id is hex"));
    }
    repo.write("scratch.tree", &raw);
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
    let base = repo
        .git(&["commit-tree", &tree, "-m", "hostile"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &tree, "-p", &base, "-m", "same tree"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}

/// Writes a tree object with `hash-object --literally` from `(mode, name, id)`
/// entries, in the order given (git's order is the caller's job), and returns
/// its id. Modes are octal text and can be any a tree may hold on disk.
pub(super) fn literal_tree(repo: &mut RepoBuilder, entries: &[(&str, &str, &str)]) -> String {
    let mut raw = Vec::new();
    for (mode, name, id) in entries {
        raw.extend_from_slice(format!("{mode} {name}\0").as_bytes());
        raw.extend(unhex(id).expect("an object id is hex"));
    }
    repo.write("scratch.tree", &raw);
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

/// Entries with file modes that carry extra permission bits on top of a
/// symlink or a gitlink: `lnk` is 120755 and names a blob, `sub` is 160001 and
/// names a commit that is not in the repository. Git reads the type from the
/// upper bits, so these are a symlink and a submodule. `base` has `code.txt`
/// only; `head` adds the two entries.
///
/// Not git-safe: no git client writes such modes, and a test must not run
/// system git on them (R17b). It runs no program. Every oid is resolved here,
/// and git is not called after the last write.
pub fn odd_modes() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("code.txt", b"one\n");
    repo.write("target", b"code.txt");
    repo.commit("seed");
    let code = repo.git(&["rev-parse", "HEAD:code.txt"]).trim().to_owned();
    let target = repo.git(&["rev-parse", "HEAD:target"]).trim().to_owned();
    let not_stored = "1".repeat(40);
    let before = literal_tree(&mut repo, &[("100644", "code.txt", &code)]);
    let after = literal_tree(
        &mut repo,
        &[
            ("100644", "code.txt", &code),
            ("120755", "lnk", &target),
            ("160001", "sub", &not_stored),
        ],
    );
    let base = repo
        .git(&["commit-tree", &before, "-m", "base"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &after, "-p", &base, "-m", "head"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}

/// Name of the entry in `hostile_tree_diff` that has a file mode and names a
/// tree.
pub const LYING_FILE_PATH: &str = "fake_blob";
/// Name of the entry in `hostile_tree_diff` that has a directory mode and
/// names a blob, where `base` has no such entry.
pub const LYING_DIR_PATH: &str = "fake_dir";
/// Name of the entry in `hostile_tree_diff` that has a directory mode and
/// names a blob, where `base` has a real directory of that name.
pub const LYING_MOVED_PATH: &str = "moved";
/// The file under `moved` in `base`. It is gone in `head`.
pub const LYING_MOVED_INNER: &str = "moved/inner.txt";

/// `hostile_tree` with trees that differ, so the diff reaches the entries.
/// `base` is an honest commit. `head` has, next to two ordinary changed files
/// (`a_ok.txt`, `z_ok.txt`):
/// * `fake_blob`, mode 100644, which names a tree (an addition);
/// * `fake_dir`, mode 040000, which names a blob (an addition);
/// * `moved`, mode 040000, which names a blob, where `base` has a real
///   directory of that name with one file (`moved/inner.txt`) in it.
///
/// Not git-safe: git may refuse or misread such a tree, and a test must not
/// run system git on it (R17b). It runs no program. Every oid is resolved
/// here, and git is not called after the last write.
pub fn hostile_tree_diff() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("a_ok.txt", b"one\ntwo\n");
    repo.write("z_ok.txt", b"alpha\nbeta\n");
    repo.write(LYING_MOVED_INNER, b"inside\n");
    repo.write("payload", b"not a tree\n");
    let base = repo.commit("seed");
    let resolve = |repo: &RepoBuilder, spec: &str| repo.git(&["rev-parse", spec]).trim().to_owned();
    let payload = resolve(&repo, "HEAD:payload");
    let a_tree = resolve(&repo, "HEAD:moved");
    let a_new = hash_blob(&mut repo, b"one\nTWO\n");
    let z_new = hash_blob(&mut repo, b"alpha\nBETA\n");
    // Entries in git's order: a directory sorts as its name plus a slash.
    let tree = literal_tree(
        &mut repo,
        &[
            ("100644", "a_ok.txt", &a_new),
            ("100644", LYING_FILE_PATH, &a_tree),
            ("40000", LYING_DIR_PATH, &payload),
            ("40000", LYING_MOVED_PATH, &payload),
            ("100644", "payload", &payload),
            ("100644", "z_ok.txt", &z_new),
        ],
    );
    let head = repo
        .git(&["commit-tree", &tree, "-p", &base, "-m", "lying entries"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}

/// A file becomes a directory-mode entry that names a blob, and the reverse, at
/// the same path (R34). `base` has `swap_a` (a file) and `swap_b` (a directory
/// mode that names a blob). `head` has `swap_a` as a directory mode that names
/// a blob, `swap_b` as a file, and `moved_a.txt` with the bytes `swap_a` had,
/// so a rename search would pair it with the file that went away. Both
/// commits lie, so the lying entry is the only thing at its path on one side
/// and a file is at the same path on the other.
///
/// Not git-safe, like `hostile_tree_diff` (R17b). It runs no program, and git
/// is not called after the last write.
pub fn hostile_tree_swap() -> Scenario {
    let mut repo = RepoBuilder::new();
    let keep = hash_blob(&mut repo, b"keep\n");
    let moved = hash_blob(&mut repo, b"moving content\nsecond line\n");
    let other = hash_blob(&mut repo, b"other\n");
    let before = literal_tree(
        &mut repo,
        &[
            ("100644", "keep.txt", &keep),
            ("100644", "swap_a", &moved),
            ("40000", "swap_b", &keep),
        ],
    );
    let after = literal_tree(
        &mut repo,
        &[
            ("100644", "keep.txt", &keep),
            ("100644", "moved_a.txt", &moved),
            ("40000", "swap_a", &keep),
            ("100644", "swap_b", &other),
        ],
    );
    let base = repo
        .git(&["commit-tree", &before, "-m", "base"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &after, "-p", &base, "-m", "head"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}

/// Names of the entries in `hostile_dir_modes` that have a directory type with
/// permission bits (mode 040755) and name a blob.
pub const ODD_DIR_ADDED: &str = "odd_add";
pub const ODD_DIR_DELETED: &str = "odd_del";
pub const ODD_DIR_MODIFIED: &str = "odd_mod";

/// Directory entries whose mode is not exactly 040000 but has the directory
/// type bits (040755), and that name a blob. git reads the type from the upper
/// bits, so these are directories that do not hold: one added in `head`
/// (`odd_add`), one deleted (`odd_del`), and one that names another blob in
/// each commit (`odd_mod`). `x.txt` is an ordinary changed file.
///
/// Not git-safe, like `hostile_tree_diff` (R17b). It runs no program, and git
/// is not called after the last write.
pub fn hostile_dir_modes() -> Scenario {
    let mut repo = RepoBuilder::new();
    let a = hash_blob(&mut repo, b"aaa\n");
    let c = hash_blob(&mut repo, b"ccc\n");
    let hidden = hash_blob(&mut repo, b"hidden payload\n");
    let x1 = hash_blob(&mut repo, b"one\n");
    let x2 = hash_blob(&mut repo, b"two\n");
    let before = literal_tree(
        &mut repo,
        &[
            ("40755", ODD_DIR_DELETED, &hidden),
            ("40755", ODD_DIR_MODIFIED, &a),
            ("100644", "x.txt", &x1),
        ],
    );
    let after = literal_tree(
        &mut repo,
        &[
            ("40755", ODD_DIR_ADDED, &hidden),
            ("40755", ODD_DIR_MODIFIED, &c),
            ("100644", "x.txt", &x2),
        ],
    );
    let base = repo
        .git(&["commit-tree", &before, "-m", "base"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &after, "-p", &base, "-m", "head"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}

/// `n` directory entries (mode 040755) that name a blob in both commits, a
/// different blob in each, so each is a modification of a "directory" that is
/// not one (R34). The diff lists them as tree-to-tree modifications, and each
/// becomes a file unit of its own. A hostile head can carry any number of them,
/// so the count of changed files has to count them (R35). The entries are
/// `lie00`, `lie01`, and so on.
///
/// Not git-safe, like `hostile_dir_modes` (R17b), and exported by name only.
/// It runs no program, and git is not called after the last write.
pub fn lying_dir_modifications(n: usize) -> Scenario {
    let mut repo = RepoBuilder::new();
    let a = hash_blob(&mut repo, b"aaa\n");
    let c = hash_blob(&mut repo, b"ccc\n");
    let names: Vec<String> = (0..n).map(|i| format!("lie{i:02}")).collect();
    let tree = |repo: &mut RepoBuilder, id: &str| {
        let entries: Vec<(&str, &str, &str)> = names
            .iter()
            .map(|name| ("40755", name.as_str(), id))
            .collect();
        literal_tree(repo, &entries)
    };
    let (before, after) = (tree(&mut repo, &a), tree(&mut repo, &c));
    let base = repo
        .git(&["commit-tree", &before, "-m", "base"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &after, "-p", &base, "-m", "head"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}

/// A chain of `depth` nested directories (`d/d/d/.../f.txt`) with one file at
/// the bottom, whose content changes between `base` and `head`. A change of one
/// file, `depth` directories deep (R38). The tree is written with plumbing, in
/// a few git calls, because no file system holds a path this long.
///
/// Git-safe: the tree is an ordinary one. It runs no program of the reviewed
/// repository.
pub fn deep_chain(depth: usize) -> Scenario {
    let mut repo = RepoBuilder::new();
    let path = format!("{}f.txt", "d/".repeat(depth));
    let commit = |repo: &mut RepoBuilder, content: &[u8], parent: Option<&str>| {
        let blob = hash_blob(repo, content);
        repo.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},{path}"),
        ]);
        let tree = repo.git(&["write-tree"]).trim().to_owned();
        let mut args = vec!["commit-tree", &tree, "-m", "chain"];
        if let Some(parent) = parent {
            args.extend(["-p", parent]);
        }
        repo.git(&args).trim().to_owned()
    };
    let base = commit(&mut repo, b"one\n", None);
    let head = commit(&mut repo, b"two\n", Some(&base));
    Scenario { repo, base, head }
}

/// Two commits that both hold a file at each of `paths`, with content `one` in
/// `base` and `two` in `head`: every file changes. The paths are put in the
/// index with plumbing, so they may be longer than a file system allows.
fn changed_at(paths: &[String]) -> Scenario {
    let mut repo = RepoBuilder::new();
    let commit = |repo: &mut RepoBuilder, content: &[u8], parent: Option<&str>| {
        let blob = hash_blob(repo, content);
        let infos: Vec<String> = paths.iter().map(|p| format!("100644,{blob},{p}")).collect();
        let mut args = vec!["update-index", "--add"];
        for info in &infos {
            args.extend(["--cacheinfo", info]);
        }
        repo.git(&args);
        let tree = repo.git(&["write-tree"]).trim().to_owned();
        let mut args = vec!["commit-tree", &tree, "-m", "paths"];
        if let Some(parent) = parent {
            args.extend(["-p", parent]);
        }
        repo.git(&args).trim().to_owned()
    };
    let base = commit(&mut repo, b"one\n", None);
    let head = commit(&mut repo, b"two\n", Some(&base));
    Scenario { repo, base, head }
}

/// `chains` disjoint chains of `depth` nested directories, each with one file
/// at the bottom, all changed (R38). `c000/d/d/.../f.txt`, and so on. Each
/// chain is `depth + 1` directories (the first is `cNNN`) and one file.
pub fn deep_chains(chains: usize, depth: usize) -> Scenario {
    let paths: Vec<String> = (0..chains)
        .map(|i| format!("c{i:03}/{}f.txt", "d/".repeat(depth)))
        .collect();
    changed_at(&paths)
}

/// One changed file at `x.../x.../f.txt`, with `dirs` directories whose names
/// are `name_len` bytes long: a path of `dirs * (name_len + 1) + 5` bytes (R38).
pub fn long_path(dirs: usize, name_len: usize) -> Scenario {
    let path = format!("{}f.txt", format!("{}/", "x".repeat(name_len)).repeat(dirs));
    changed_at(&[path])
}

/// `n` directory entries that name the same real subtree in both commits, once
/// with the mode written `40000` and once `040000` (a leading zero git does not
/// write). The trees differ in bytes, and the entries are the same directory.
/// Whatever the diff makes of them, it must not make files of them (R35).
///
/// Not git-safe, like `hostile_dir_modes` (R17b), and exported by name only.
pub fn mode_spellings(n: usize) -> Scenario {
    let mut repo = RepoBuilder::new();
    let blob = hash_blob(&mut repo, b"inside\n");
    let sub = literal_tree(&mut repo, &[("100644", "x.txt", &blob)]);
    let names: Vec<String> = (0..n).map(|i| format!("dir{i:03}")).collect();
    let tree = |repo: &mut RepoBuilder, mode: &str| {
        let entries: Vec<(&str, &str, &str)> = names
            .iter()
            .map(|name| (mode, name.as_str(), sub.as_str()))
            .collect();
        literal_tree(repo, &entries)
    };
    let (before, after) = (tree(&mut repo, "40000"), tree(&mut repo, "040000"));
    let base = repo
        .git(&["commit-tree", &before, "-m", "base"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &after, "-p", &base, "-m", "head"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}

/// The path of the lying entry in `hostile_config_entry`.
pub const HOSTILE_CONFIG_PATH: &str = ".review-tool/config.toml";

/// The config file entry of the rules commit lies: `.review-tool` is a real
/// directory, and `config.toml` in it has mode 100644 and names a tree. `base`
/// and `head` both carry it, and `code.txt` differs, so the diff itself is
/// honest and only the config read meets the lie. A model of this range must
/// fail, never fall back to the built-in rules unseen (R34).
///
/// Not git-safe, and not in `openable_scenarios`: every model of it is an
/// error, and the registry loops build a model of each entry. Exported by name,
/// like `shallow`. It runs no program, and git is not called after the last
/// write.
pub fn hostile_config_entry() -> Scenario {
    let mut repo = RepoBuilder::new();
    let base_code = hash_blob(&mut repo, b"one\n");
    let head_code = hash_blob(&mut repo, b"two\n");
    // Any tree will do as the object the file-mode entry names.
    let empty = literal_tree(&mut repo, &[]);
    let dir = literal_tree(&mut repo, &[("100644", "config.toml", &empty)]);
    let tree = |repo: &mut RepoBuilder, code: &str| {
        literal_tree(
            repo,
            &[
                ("40000", ".review-tool", &dir),
                ("100644", "code.txt", code),
            ],
        )
    };
    let (before, after) = (tree(&mut repo, &base_code), tree(&mut repo, &head_code));
    let base = repo
        .git(&["commit-tree", &before, "-m", "base"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &after, "-p", &base, "-m", "head"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}

/// A tree with `code.txt` (the blob `code`) and a `.review-tool/config.toml`
/// entry that is `lie`: mode 100644 naming a tree (R34), or no config at all.
fn config_tree(repo: &mut RepoBuilder, code: &str, lie: bool) -> String {
    if !lie {
        return literal_tree(repo, &[("100644", "code.txt", code)]);
    }
    let empty = literal_tree(repo, &[]);
    let dir = literal_tree(repo, &[("100644", "config.toml", &empty)]);
    // Entries are sorted by name: `.review-tool` before `code.txt`.
    literal_tree(
        repo,
        &[
            ("40000", ".review-tool", &dir),
            ("100644", "code.txt", code),
        ],
    )
}

pub(super) fn commit_tree(
    repo: &mut RepoBuilder,
    tree: &str,
    parent: Option<&str>,
    msg: &str,
) -> String {
    let mut args = vec!["commit-tree", tree];
    if let Some(p) = parent {
        args.extend(["-p", p]);
    }
    args.extend(["-m", msg]);
    repo.git(&args).trim().to_owned()
}

/// The config file entry lies in the merge base, and only there: `base` and
/// `head` are clean children of one fork commit whose `.review-tool/config.toml`
/// has mode 100644 and names a tree. The rules commit (`base`) has no config,
/// so the lie is met only when the merge base's config is read for the union
/// (R41). A model of this range must fail, never skip the merge base's config
/// (R34, F5).
///
/// Exported by name only, like `hostile_config_entry`: every model of it is an
/// error. It runs no program, and git is not called after the last write.
pub fn hostile_config_at_merge_base() -> Scenario {
    let mut repo = RepoBuilder::new();
    let blobs: Vec<String> = ["zero\n", "one\n", "two\n"]
        .iter()
        .map(|t| hash_blob(&mut repo, t.as_bytes()))
        .collect();
    let fork_tree = config_tree(&mut repo, &blobs[0], true);
    let base_tree = config_tree(&mut repo, &blobs[1], false);
    let head_tree = config_tree(&mut repo, &blobs[2], false);
    let fork = commit_tree(&mut repo, &fork_tree, None, "fork");
    let base = commit_tree(&mut repo, &base_tree, Some(&fork), "base");
    let head = commit_tree(&mut repo, &head_tree, Some(&fork), "head");
    Scenario { repo, base, head }
}

/// The config file entry lies in `base`, and the rules commit is another, clean
/// commit: with an explicit `--rules` the config of `base` is read for the union
/// (R41). Returns the scenario and the id of the clean rules commit, which is
/// not a branch tip of `base` or `head` (they share only the fork). A model of
/// `base`..`head` with `Some(rules)` must fail (R34, F5).
///
/// Exported by name only. It runs no program, and git is not called after the
/// last write.
pub fn hostile_config_at_explicit_base() -> (Scenario, String) {
    let mut repo = RepoBuilder::new();
    let blobs: Vec<String> = ["zero\n", "one\n", "two\n", "three\n"]
        .iter()
        .map(|t| hash_blob(&mut repo, t.as_bytes()))
        .collect();
    let fork_tree = config_tree(&mut repo, &blobs[0], false);
    let base_tree = config_tree(&mut repo, &blobs[1], true);
    let head_tree = config_tree(&mut repo, &blobs[2], false);
    let rules_tree = config_tree(&mut repo, &blobs[3], false);
    let fork = commit_tree(&mut repo, &fork_tree, None, "fork");
    let base = commit_tree(&mut repo, &base_tree, Some(&fork), "base");
    let head = commit_tree(&mut repo, &head_tree, Some(&fork), "head");
    let rules = commit_tree(&mut repo, &rules_tree, Some(&fork), "rules");
    (Scenario { repo, base, head }, rules)
}

/// The directory that holds the config file lies in the rules commit:
/// `.review-tool` has mode 040000 and names a blob. `base` and `head` both
/// carry it, and `code.txt` differs, so the diff is honest and only the config
/// read meets the lie. A model of this range must fail, never fall back to the
/// built-in rules unseen (R34, I4).
///
/// Exported by name only, like `hostile_config_entry`: every model of it is an
/// error. It runs no program, and git is not called after the last write.
pub fn hostile_config_parent() -> Scenario {
    let mut repo = RepoBuilder::new();
    let payload = hash_blob(&mut repo, b"[tiers]\n");
    let base_code = hash_blob(&mut repo, b"one\n");
    let head_code = hash_blob(&mut repo, b"two\n");
    let tree = |repo: &mut RepoBuilder, code: &str| {
        literal_tree(
            repo,
            &[
                ("40000", ".review-tool", &payload),
                ("100644", "code.txt", code),
            ],
        )
    };
    let (before, after) = (tree(&mut repo, &base_code), tree(&mut repo, &head_code));
    let base = repo
        .git(&["commit-tree", &before, "-m", "base"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &after, "-p", &base, "-m", "head"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}
