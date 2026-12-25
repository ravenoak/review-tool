//! Scenarios that carry the tool's rules config.

use super::{GITLINK_OID, commit_index, stage_entry};
use crate::{RepoBuilder, Scenario};

/// The config file the tool records the oid of (ADR 0007).
pub const CONFIG_PATH: &str = ".review-tool/config.toml";

/// `config_in_base`: the config bytes at `base`, and the weaker bytes at `head`.
pub const CONFIG_AT_BASE: &[u8] = b"# invented rules, base\nversion = 1\n";
pub const CONFIG_AT_HEAD: &[u8] = b"# invented rules, weakened in head\nversion = 1\n";

/// The config exists at `base` (`CONFIG_AT_BASE`) and is weakened at `head`
/// (`CONFIG_AT_HEAD`). `code.txt` changes too.
pub fn config_in_base() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG_PATH, CONFIG_AT_BASE);
    repo.write("code.txt", b"one\n");
    let base = repo.commit("base");
    repo.write(CONFIG_PATH, CONFIG_AT_HEAD);
    repo.write("code.txt", b"one\ntwo\n");
    let head = repo.commit("weaken config and edit");
    Scenario { repo, base, head }
}

/// No config at `base`. `head` adds one (`CONFIG_AT_HEAD`) and edits `code.txt`.
pub fn config_only_in_head() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("code.txt", b"one\n");
    let base = repo.commit("base");
    repo.write(CONFIG_PATH, CONFIG_AT_HEAD);
    repo.write("code.txt", b"one\ntwo\n");
    let head = repo.commit("add config and edit");
    Scenario { repo, base, head }
}

/// The config bytes on trunk, and in the stack parent that weakens them.
pub const TRUNK_CONFIG: &[u8] = b"# invented rules, trunk\nversion = 1\n";
pub const PARENT_CONFIG: &[u8] = b"# invented rules, parent weakened them\nversion = 1\n";

/// A stack: trunk (tag `trunk`, config `TRUNK_CONFIG`), then branch `parent`
/// with a weakened config (`PARENT_CONFIG`), then branch `child`. `base` is the
/// parent tip and `head` the child tip. HEAD ends on `main` (the trunk).
pub fn stack() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG_PATH, TRUNK_CONFIG);
    repo.write("code.txt", b"one\n");
    let trunk = repo.commit("trunk");
    repo.git(&["tag", "trunk", &trunk]);
    repo.git(&["checkout", "--quiet", "-b", "parent"]);
    repo.write(CONFIG_PATH, PARENT_CONFIG);
    repo.write("code.txt", b"one\nparent\n");
    let base = repo.commit("parent weakens the config");
    repo.git(&["checkout", "--quiet", "-b", "child"]);
    repo.write("code.txt", b"one\nparent\nchild\n");
    let head = repo.commit("child");
    repo.checkout("main");
    Scenario { repo, base, head }
}

/// `.review-tool` is a symlink to `elsewhere`, which holds a `config.toml`. The
/// config path therefore goes through a symlinked directory at `base` and `head`.
pub fn config_symlinked_parent() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("elsewhere/config.toml", CONFIG_AT_BASE);
    repo.symlink(".review-tool", "elsewhere");
    repo.write("code.txt", b"one\n");
    let base = repo.commit("base");
    repo.write("code.txt", b"one\ntwo\n");
    let head = repo.commit("edit");
    Scenario { repo, base, head }
}

/// `.review-tool` is a gitlink (mode 160000, an object that no store holds) at
/// `base` and `head`, so the config path goes through a submodule.
pub fn config_gitlink_parent() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("code.txt", b"one\n");
    repo.git(&["add", "--all"]);
    stage_entry(&mut repo, "160000", GITLINK_OID, b".review-tool");
    let base = commit_index(&mut repo, "base");
    repo.write("code.txt", b"one\ntwo\n");
    repo.git(&["add", "--", "code.txt"]);
    let head = commit_index(&mut repo, "edit");
    Scenario { repo, base, head }
}

/// The config on the fork commit, and the one `base` moves it to afterwards.
pub const CONFIG_AT_FORK: &[u8] = b"# invented rules, at the fork\nversion = 1\n";
pub const CONFIG_MOVED_ON_BASE: &[u8] =
    b"# invented rules, changed on base after the fork\nversion = 1\n";

/// Like `diverged`, with a config. The fork commit (tag `fork`) has
/// `CONFIG_AT_FORK`. `base` (tip of `main`) changed it to
/// `CONFIG_MOVED_ON_BASE` after the fork. `head` (tip of `feature`) leaves it
/// alone and edits `code.txt`. So the config at `base` differs from the config
/// at the merge base, and `rules: None` must read `base`'s (ADR 0010, I4).
pub fn config_moved_after_fork() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG_PATH, CONFIG_AT_FORK);
    repo.write("code.txt", b"one\n");
    let fork = repo.commit("fork");
    repo.git(&["tag", "fork", &fork]);
    repo.write(CONFIG_PATH, CONFIG_MOVED_ON_BASE);
    let base = repo.commit("main moves the config");
    repo.git(&["checkout", "--quiet", "-b", "feature", &fork]);
    repo.write("code.txt", b"one\ntwo\n");
    let head = repo.commit("feature edits code");
    repo.checkout("main");
    Scenario { repo, base, head }
}
