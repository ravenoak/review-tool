//! Reads the rule sources of a model: the rules commit's config and, for the
//! union, the merge base's and the `base` commit's (ADR 0010, ADR 0020, R41).
//!
//! STUB (RED): reads the rules commit only and applies no parsing.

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

/// STUB: the M0b behavior. One oid, built-in rules, the config's blob id.
pub(crate) fn read_rule_sources(
    repo: &Repo,
    rules: gix::ObjectId,
    _base: gix::ObjectId,
    _merge_base: gix::ObjectId,
    _explicit: bool,
    opts: &Options,
) -> Result<RuleSources, Error> {
    let mut config = Config {
        source: "builtin".to_owned(),
        path: CONFIG_PATH.to_owned(),
        oid: None,
        reason: None,
        error: None,
    };
    if let Found::File(oid) = repo.find_file(rules, CONFIG_PATH)? {
        if repo.blob_size(oid)? > opts.max_blob_bytes {
            config.reason = Some(Reason::TooLarge);
        } else {
            config.source = "rules".to_owned();
            config.oid = Some(oid.to_string());
        }
    }
    Ok(RuleSources {
        oids: vec![rules],
        rules: RuleSet::builtin().clone(),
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
