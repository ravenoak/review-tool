//! Scenarios for the rules config and the rules union (ADR 0020, R39 to R44).
//! Builders only: the tests that use them live in `review-core`. Every config
//! and name here is invented.

use crate::{RepoBuilder, Scenario};

use super::config::CONFIG_PATH;

/// The config at `base` of `governance_and_config_change`: one tier line.
pub const GOVERNANCE_CONFIG_AT_BASE: &[u8] = b"version = 1\n[tiers]\nt1 = [\"lib/**\"]\n";
/// The config at `head` of `governance_and_config_change`: it also lowers `gen/`.
pub const GOVERNANCE_CONFIG_AT_HEAD: &[u8] =
    b"version = 1\n[tiers]\nt1 = [\"lib/**\"]\nt3 = [\"gen/**\"]\n";

/// The base config has `t1 = ["lib/**"]`. `head` edits `AGENTS.md`, `lib/a.rs`
/// and the config. So a governance file, a file the config raises, and the
/// config itself change together.
pub fn governance_and_config_change() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG_PATH, GOVERNANCE_CONFIG_AT_BASE);
    repo.write("AGENTS.md", b"rule one\n");
    repo.write("lib/a.rs", b"fn a() {}\n");
    repo.write("src/b.rs", b"fn b() {}\n");
    let base = repo.commit("base");
    repo.write(CONFIG_PATH, GOVERNANCE_CONFIG_AT_HEAD);
    repo.write("AGENTS.md", b"rule one\nrule two\n");
    repo.write("lib/a.rs", b"fn a() {}\nfn a2() {}\n");
    repo.write("src/b.rs", b"fn b() {}\nfn b2() {}\n");
    let head = repo.commit("edit rules, governance and code");
    Scenario { repo, base, head }
}

/// The config at the fork commit (the merge base of `rules_union`).
pub const UNION_CONFIG_AT_FORK: &[u8] = b"version = 1\n[tiers]\nt0 = [\"old/**\"]\n";
/// The config at the commit tagged `trunk`.
pub const UNION_CONFIG_AT_TRUNK: &[u8] = b"version = 1\n[tiers]\nt0 = [\"trunk/**\"]\n";
/// The config at `base`, the tip of `main`.
pub const UNION_CONFIG_AT_BASE: &[u8] = b"version = 1\n[tiers]\nt0 = [\"new/**\"]\n";

/// A diverged history with a config at three points. The fork commit (tag
/// `fork`, the merge base) has `t0 = ["old/**"]`. `main` then moves to a commit
/// tagged `trunk` (`t0 = ["trunk/**"]`) and on to `base` (`t0 = ["new/**"]`).
/// `head` (tip of `feature`, from the fork) edits `old/a.txt`, `new/a.txt`,
/// `trunk/a.txt` and `other/a.txt`. HEAD ends on `main`.
///
/// Without `--rules` the rules commit is `base`, the merge base adds `old/**`.
/// With `--rules trunk` the oids are `trunk`, the merge base and `base`.
pub fn rules_union() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG_PATH, UNION_CONFIG_AT_FORK);
    for dir in ["old", "new", "trunk", "other"] {
        repo.write(format!("{dir}/a.txt"), b"one\n");
    }
    let fork = repo.commit("fork");
    repo.git(&["tag", "fork", &fork]);
    repo.write(CONFIG_PATH, UNION_CONFIG_AT_TRUNK);
    let trunk = repo.commit("trunk moves the config");
    repo.git(&["tag", "trunk", &trunk]);
    repo.write(CONFIG_PATH, UNION_CONFIG_AT_BASE);
    let base = repo.commit("main moves the config again");
    repo.git(&["checkout", "--quiet", "-b", "feature", &fork]);
    for dir in ["old", "new", "trunk", "other"] {
        repo.write(format!("{dir}/a.txt"), b"one\ntwo\n");
    }
    let head = repo.commit("feature edits every directory");
    repo.checkout("main");
    Scenario { repo, base, head }
}

/// The codes of `ConfigError`, as `config.error` spells them, that `bad_config`
/// builds a scenario for.
pub const BAD_CONFIG_CODES: [&str; 6] = [
    "parse_error",
    "unknown_version",
    "unknown_key",
    "invalid_glob",
    "negated_glob",
    "too_many_globs",
];

/// The bytes of a config that is unusable for the reason `code` names. `None`
/// for a code that is not in `BAD_CONFIG_CODES`.
pub fn bad_config_bytes(code: &str) -> Option<Vec<u8>> {
    let text = match code {
        "parse_error" => "version = 1\n[tiers\n".to_owned(),
        "unknown_version" => "version = 2\n".to_owned(),
        "unknown_key" => "version = 1\nowner = \"x\"\n".to_owned(),
        "invalid_glob" => "version = 1\n[tiers]\nt1 = [\"docs/\"]\n".to_owned(),
        "negated_glob" => "version = 1\n[tiers]\nt1 = [\"!docs/**\"]\n".to_owned(),
        "too_many_globs" => {
            let globs: Vec<String> = (0..2049).map(|i| format!("\"g{i}/**\"")).collect();
            format!("version = 1\n[tiers]\nt1 = [{}]\n", globs.join(","))
        }
        _ => return None,
    };
    Some(text.into_bytes())
}

/// The config at `base` is unusable for the reason `code` names (one of
/// `BAD_CONFIG_CODES`). `head` edits `lib/a.rs` and `AGENTS.md`. Panics on any
/// other code: a fixture that cannot be built is a test bug.
pub fn bad_config(code: &str) -> Scenario {
    let bytes = bad_config_bytes(code).unwrap_or_else(|| panic!("no bad config named {code}"));
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG_PATH, &bytes);
    repo.write("AGENTS.md", b"rule one\n");
    repo.write("lib/a.rs", b"fn a() {}\n");
    let base = repo.commit("base");
    repo.write("AGENTS.md", b"rule one\nrule two\n");
    repo.write("lib/a.rs", b"fn a() {}\nfn a2() {}\n");
    let head = repo.commit("edit");
    Scenario { repo, base, head }
}

/// A config that would raise `src/**` to the top tier.
pub const RAISING_CONFIG: &[u8] = b"version = 1\n[tiers]\nt0 = [\"src/**\"]\n";

/// No config at `base`. `head` adds `RAISING_CONFIG` and edits `src/a.rs`. The
/// work tree holds the head config too. Under I4 the config is ignored and
/// `src/a.rs` stays at the default tier.
pub fn config_in_head_only() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("src/a.rs", b"fn a() {}\n");
    let base = repo.commit("base");
    repo.write(CONFIG_PATH, RAISING_CONFIG);
    repo.write("src/a.rs", b"fn a() {}\nfn a2() {}\n");
    let head = repo.commit("add a config and edit");
    Scenario { repo, base, head }
}

/// `.review-tool/config.toml` is a symlink (to a file that holds
/// `RAISING_CONFIG`) at `base` and `head`. A symlink is not a regular file, so
/// the config is read as absent and the built-in rules apply. `head` edits
/// `src/a.rs`.
pub fn config_symlink() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("elsewhere.toml", RAISING_CONFIG);
    repo.symlink(CONFIG_PATH, "../elsewhere.toml");
    repo.write("src/a.rs", b"fn a() {}\n");
    let base = repo.commit("base");
    repo.write("src/a.rs", b"fn a() {}\nfn a2() {}\n");
    let head = repo.commit("edit");
    Scenario { repo, base, head }
}
