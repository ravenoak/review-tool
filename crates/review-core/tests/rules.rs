//! Tests for the rule sources (ADR 0020, R41, R42): which commits the rules come
//! from, the order of `rules.oids`, and what a bad config does. The tiers these
//! rules give are checked inside the crate (`model/rules.rs`), where the rule
//! set itself is visible, and on hunks in `classification.rs`.

use review_core::{Error, Model, Options, build_model};
use review_testkit::{
    BAD_CONFIG_CODES, Scenario, bad_config, config_in_head_only, config_symlink,
    governance_and_config_change, hostile_config_entry, hostile_config_parent, rename_pure,
    rules_union,
};

fn model(s: &Scenario, rules: Option<&str>) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, rules, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

fn rev(s: &mut Scenario, spec: &str) -> String {
    s.repo.git(&["rev-parse", spec]).trim().to_owned()
}

#[test]
fn rules_oids_list_rules_merge_base_and_explicit_base_in_order() {
    let mut s = rules_union();
    let fork = rev(&mut s, "fork");
    let trunk = rev(&mut s, "trunk");
    let base = s.base.clone();
    // Without --rules the rules commit is `base`, then the merge base.
    let m = model(&s, None);
    assert!(!m.rules.explicit);
    assert_eq!(m.rules.oids, [base.clone(), fork.clone()]);
    assert_eq!(m.revisions.merge_base, fork);
    // With --rules the order is rules commit, merge base, then `base`.
    let m = model(&s, Some("trunk"));
    assert!(m.rules.explicit);
    assert_eq!(m.rules.oids, [trunk, fork, base]);
}

#[test]
fn rules_oids_have_no_repeats_when_the_commits_coincide() {
    // A linear history: `base` is the merge base.
    let mut s = rename_pure();
    let base = s.base.clone();
    let head = s.head.clone();
    assert_eq!(rev(&mut s, &base), base);
    let m = model(&s, None);
    assert_eq!(m.revisions.merge_base, base);
    assert_eq!(m.rules.oids, std::slice::from_ref(&base));
    // An explicit rules commit that is `base`: all three coincide.
    let m = model(&s, Some(&base));
    assert_eq!(m.rules.oids, std::slice::from_ref(&base));
    // An explicit rules commit that is `head`: head, then the merge base, which is `base`.
    let m = model(&s, Some(&head));
    assert_eq!(m.rules.oids, [head, base]);
}

#[test]
fn bad_config_at_the_rules_commit_sets_error_and_uses_builtins() {
    for code in BAD_CONFIG_CODES {
        let mut s = bad_config(code);
        let spec = format!("{}:.review-tool/config.toml", s.base);
        let blob = rev(&mut s, &spec);
        let m = model(&s, None);
        assert_eq!(m.config.error.as_deref(), Some(code), "{code}");
        assert_eq!(m.config.source, "builtin", "{code}: built-ins apply");
        assert_eq!(
            m.config.oid.as_deref(),
            Some(blob.as_str()),
            "{code}: the rejected file is named"
        );
        assert_eq!(m.config.reason, None, "{code}");
        let json: serde_json::Value = serde_json::from_str(&m.to_json()).unwrap();
        assert_eq!(json["config"]["error"], code, "{code}");
    }
}

#[test]
fn no_error_field_when_the_config_is_fine() {
    for s in [governance_and_config_change(), config_in_head_only()] {
        let m = model(&s, None);
        assert_eq!(m.config.error, None);
        let json: serde_json::Value = serde_json::from_str(&m.to_json()).unwrap();
        assert!(json["config"].get("error").is_none(), "{json}");
    }
    let mut s = governance_and_config_change();
    let spec = format!("{}:.review-tool/config.toml", s.base);
    let blob = rev(&mut s, &spec);
    let m = model(&s, None);
    assert_eq!(m.config.source, "rules");
    assert_eq!(m.config.oid.as_deref(), Some(blob.as_str()));
}

/// The decision: only the rules commit's config sets `config.error`. A bad
/// config at the merge base adds nothing, raises nothing, and `rules.oids` still
/// lists the commit.
#[test]
fn a_bad_config_at_the_merge_base_does_not_set_error_but_is_ignored() {
    let mut repo = review_testkit::RepoBuilder::new();
    repo.write(".review-tool/config.toml", b"version = 99\n");
    repo.write("a.txt", b"one\n");
    let fork = repo.commit("fork with a config no one can read");
    repo.write(".review-tool/config.toml", b"version = 1\n");
    let base = repo.commit("main fixes it");
    repo.git(&["checkout", "--quiet", "-b", "feature", &fork]);
    repo.write("a.txt", b"one\ntwo\n");
    let head = repo.commit("feature");
    repo.checkout("main");
    let s = Scenario {
        repo,
        base: base.clone(),
        head,
    };
    let m = model(&s, None);
    assert_eq!(m.rules.oids, [base, fork]);
    assert_eq!(m.config.error, None);
    assert_eq!(m.config.source, "rules");
}

/// The config path is a symlink: it is not read, and nothing says "error".
#[test]
fn config_path_that_is_a_symlink_is_builtin() {
    let s = config_symlink();
    let m = model(&s, None);
    assert_eq!(m.config.source, "builtin");
    assert_eq!(m.config.oid, None);
    assert_eq!(m.config.error, None);
    assert_eq!(m.config.reason, None);
}

#[test]
fn a_config_that_exists_only_in_head_is_not_a_source() {
    let s = config_in_head_only();
    let m = model(&s, None);
    assert_eq!(m.config.source, "builtin");
    assert_eq!(m.config.oid, None);
    assert_eq!(m.rules.oids.len(), 1);
}

/// R34, existing behavior: a config entry or a directory on its path that lies
/// about its object is an error for the rules commit, never built-in rules.
#[test]
fn a_lying_dir_entry_on_the_config_path_fails_closed() {
    for s in [hostile_config_entry(), hostile_config_parent()] {
        match build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()) {
            Err(Error::Git(_)) => {}
            other => panic!("expected Error::Git, got {other:?}"),
        }
    }
}
