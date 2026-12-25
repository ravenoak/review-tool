//! Reads the rule sources of a model: the rules commit's config and, for the
//! union, the merge base's and the `base` commit's (ADR 0010, ADR 0020, R41).
//!
//! Config in `head` and in the work tree is never consulted: only the trees of
//! the source commits are (I4). The verifier calls the same function, so the
//! rules it checks against are the ones the engine used.

use super::{CONFIG_PATH, Config, Reason};
use crate::{Error, Found, Options, Repo, RuleSet};

/// The rule sources of one model.
pub(crate) struct RuleSources {
    /// The rule-source commits, without repeats: the rules commit, the merge
    /// base, and `base` when `rules` was explicit.
    pub oids: Vec<gix::ObjectId>,
    /// The rules in force.
    pub rules: RuleSet,
    /// The model's `config` field: the rules commit's config.
    pub config: Config,
}

/// What one commit holds at the config path.
enum ConfigFile {
    /// No regular file there. A path that runs through a symlink, a gitlink or
    /// a file, an entry that is a directory, a symlink or a submodule: all "no
    /// config". Nothing is followed and nothing is executed.
    Absent,
    /// A regular file over `max_blob_bytes`. It is not read (R26).
    TooLarge,
    /// A regular file within the cap: its blob id and bytes.
    Bytes(gix::ObjectId, Vec<u8>),
}

/// Reads the config file of one commit with the `max_blob_bytes` cap. The one
/// reader for the rules commit and for the other sources. A tree that lies
/// about an object on the way is an `Error::Git` (R34), never "no config".
fn read_config_file(
    repo: &Repo,
    commit: gix::ObjectId,
    opts: &Options,
) -> Result<ConfigFile, Error> {
    match repo.find_file(commit, CONFIG_PATH)? {
        Found::File(oid) => {
            if repo.blob_size(oid)? > opts.max_blob_bytes {
                Ok(ConfigFile::TooLarge)
            } else {
                Ok(ConfigFile::Bytes(oid, repo.read_blob(oid)?))
            }
        }
        Found::Missing | Found::NotAFile(_) => Ok(ConfigFile::Absent),
    }
}

/// Reads the rule sources (R41, R42).
///
/// * `oids` is `rules`, `merge_base`, and `base` when `explicit`, without
///   repeats, in that order.
/// * The rules commit's config gives the full rule set. If it is unusable
///   (`ConfigError`) the built-ins apply, `config.error` carries the code, and
///   `config.source` is `builtin` (the file's oid is still recorded). Over
///   `max_blob_bytes` it is `config.reason = too_large` (R26).
/// * The merge base and `base` add the `t0` globs of their configs only. An
///   absent, oversized or unusable one adds nothing and sets no error.
/// * A source whose config path lies about an object is an error for any of
///   the three commits: fail closed.
pub(crate) fn read_rule_sources(
    repo: &Repo,
    rules: gix::ObjectId,
    base: gix::ObjectId,
    merge_base: gix::ObjectId,
    explicit: bool,
    opts: &Options,
) -> Result<RuleSources, Error> {
    let mut oids = vec![rules];
    let others = [Some(merge_base), explicit.then_some(base)];
    for oid in others.into_iter().flatten() {
        if !oids.contains(&oid) {
            oids.push(oid);
        }
    }

    let mut config = Config {
        source: "builtin".to_owned(),
        path: CONFIG_PATH.to_owned(),
        oid: None,
        reason: None,
        error: None,
    };
    let mut set = RuleSet::builtin().clone();
    match read_config_file(repo, rules, opts)? {
        ConfigFile::Absent => {}
        ConfigFile::TooLarge => config.reason = Some(Reason::TooLarge),
        ConfigFile::Bytes(oid, bytes) => {
            config.oid = Some(oid.to_string());
            match RuleSet::parse(&bytes) {
                Ok(parsed) => {
                    config.source = "rules".to_owned();
                    set = parsed;
                }
                Err(e) => config.error = Some(e.code().to_owned()),
            }
        }
    }
    for commit in &oids[1..] {
        if let ConfigFile::Bytes(_, bytes) = read_config_file(repo, *commit, opts)?
            && let Ok(extra) = RuleSet::parse(&bytes)
        {
            set.union_t0(&extra);
        }
    }
    Ok(RuleSources {
        oids,
        rules: set,
        config,
    })
}

#[cfg(test)]
mod tests {
    use super::{RuleSources, read_rule_sources};
    use crate::{Options, Repo, Tier};
    use review_testkit::{
        RAISING_CONFIG, RepoBuilder, Scenario, bad_config, config_in_head_only, config_symlink,
        rules_union,
    };

    fn sources(s: &Scenario, rules: Option<&str>) -> RuleSources {
        let repo = Repo::open(s.repo.path()).expect("opens");
        let base = repo.resolve_commit(&s.base).unwrap();
        let head = repo.resolve_commit(&s.head).unwrap();
        let rules_id = rules.map_or(base, |r| repo.resolve_commit(r).unwrap());
        let merge_base = repo.merge_base(base, head).unwrap();
        read_rule_sources(
            &repo,
            rules_id,
            base,
            merge_base,
            rules.is_some(),
            &Options::default(),
        )
        .expect("reads")
    }

    fn tier(src: &RuleSources, path: &str) -> Tier {
        src.rules.tier_of(path.as_bytes())
    }

    #[test]
    fn merge_base_config_adds_only_t0_globs() {
        let mut repo = RepoBuilder::new();
        repo.write(
            ".review-tool/config.toml",
            b"version = 1\n[tiers]\nt0 = ['old/**']\nt1 = ['mid/**']\nt3 = ['low/**']\n",
        );
        repo.write("a.txt", b"one\n");
        let fork = repo.commit("fork");
        repo.write(
            ".review-tool/config.toml",
            b"version = 1\n[tiers]\nt0 = ['new/**']\n",
        );
        let base = repo.commit("main");
        repo.git(&["checkout", "--quiet", "-b", "feature", &fork]);
        repo.write("a.txt", b"one\ntwo\n");
        let head = repo.commit("feature");
        repo.checkout("main");
        let s = Scenario { repo, base, head };
        let src = sources(&s, None);
        assert_eq!(tier(&src, "new/x"), Tier::T0, "the rules commit's t0");
        assert_eq!(
            tier(&src, "old/x"),
            Tier::T0,
            "the merge base's t0 is added"
        );
        assert_eq!(tier(&src, "mid/x"), Tier::T2, "its t1 is not");
        assert_eq!(tier(&src, "low/x"), Tier::T2, "its t3 is not");
    }

    #[test]
    fn base_config_is_read_only_when_rules_is_explicit_and_differs() {
        let s = rules_union();
        // Not explicit: the rules commit is `base` (new/**) and the merge base
        // adds old/**. The commit tagged `trunk` is not a source.
        let src = sources(&s, None);
        assert_eq!(tier(&src, "new/x"), Tier::T0);
        assert_eq!(tier(&src, "old/x"), Tier::T0);
        assert_eq!(tier(&src, "trunk/x"), Tier::T2);
        assert_eq!(src.oids.len(), 2);
        // Explicit `trunk`: its config is the full set, and the merge base and
        // `base` add t0 globs.
        let src = sources(&s, Some("trunk"));
        assert_eq!(tier(&src, "trunk/x"), Tier::T0);
        assert_eq!(tier(&src, "old/x"), Tier::T0);
        assert_eq!(tier(&src, "new/x"), Tier::T0, "base's config is read");
        assert_eq!(tier(&src, "other/x"), Tier::T2);
        assert_eq!(src.oids.len(), 3);
    }

    /// I4: a config in head is never a source, so a path it would raise keeps
    /// its default tier.
    #[test]
    fn config_in_head_is_ignored() {
        let s = config_in_head_only();
        let src = sources(&s, None);
        assert_eq!(tier(&src, "src/a.rs"), Tier::T2);
        assert_eq!(src.config.source, "builtin");
    }

    /// I4: nor is one in the work tree, committed or not.
    #[test]
    fn config_in_the_work_tree_is_ignored() {
        let mut s = bad_config("unknown_key");
        // Replace the work tree file with a good one that raises src/**.
        s.repo.write(".review-tool/config.toml", RAISING_CONFIG);
        s.repo
            .write("untracked/.review-tool/config.toml", RAISING_CONFIG);
        let src = sources(&s, None);
        assert_eq!(src.config.error.as_deref(), Some("unknown_key"));
        assert_eq!(tier(&src, "src/a.rs"), Tier::T2);
    }

    #[test]
    fn a_symlinked_config_gives_builtin_rules() {
        let s = config_symlink();
        let src = sources(&s, None);
        assert_eq!(tier(&src, "src/a.rs"), Tier::T2);
        assert_eq!(tier(&src, "AGENTS.md"), Tier::T0);
    }

    #[test]
    fn a_bad_config_leaves_the_builtins_in_force() {
        for code in review_testkit::BAD_CONFIG_CODES {
            let s = bad_config(code);
            let src = sources(&s, None);
            assert_eq!(tier(&src, "AGENTS.md"), Tier::T0, "{code}");
            assert_eq!(tier(&src, "lib/a.rs"), Tier::T2, "{code}");
        }
    }
}
