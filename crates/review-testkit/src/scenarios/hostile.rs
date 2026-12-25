//! Trees that no git client writes, made with `hash-object --literally`.

use crate::{RepoBuilder, Scenario};

// ---- hostile tree (Task 6 fix round) ----

/// Name of the entry in `hostile_tree` that has a directory mode and names a
/// blob. It is `.review-tool`, so the config path runs through it.
pub const HOSTILE_DIR_ENTRY: &str = ".review-tool";
/// Name of the entry in `hostile_tree` that has a file mode and names a tree.
pub const HOSTILE_FILE_ENTRY: &str = "fake_blob";

/// A tree no git client writes, made with `hash-object --literally`:
/// `.review-tool` has mode 040000 and names a blob, and `fake_blob` has mode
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

    let unhex = |h: &str| -> Vec<u8> {
        (0..h.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).expect("hex"))
            .collect()
    };
    // Entries in git's order: mode, space, name, NUL, raw id.
    let mut raw = Vec::new();
    for (mode, name, id) in [
        ("40000", HOSTILE_DIR_ENTRY, &blob),
        ("100644", "code.txt", &code),
        ("100644", HOSTILE_FILE_ENTRY, &a_tree),
    ] {
        raw.extend_from_slice(format!("{mode} {name}\0").as_bytes());
        raw.extend(unhex(id));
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
fn literal_tree(repo: &mut RepoBuilder, entries: &[(&str, &str, &str)]) -> String {
    let unhex = |h: &str| -> Vec<u8> {
        (0..h.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).expect("hex"))
            .collect()
    };
    let mut raw = Vec::new();
    for (mode, name, id) in entries {
        raw.extend_from_slice(format!("{mode} {name}\0").as_bytes());
        raw.extend(unhex(id));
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
