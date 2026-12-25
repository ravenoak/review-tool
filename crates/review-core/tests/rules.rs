//! Tests for the rule sources (ADR 0020, R41, R42): which commits the rules come
//! from, the order of `rules.oids`, and what a bad config does. The tiers these
//! rules give are checked inside the crate (`model/rules.rs`), where the rule
//! set itself is visible, and on hunks in `classification.rs`.

use review_core::{Error, Flag, Model, Options, Tier, build_model};
use review_testkit::RepoBuilder;
use review_testkit::{
    BAD_CONFIG_CODES, Scenario, bad_config, config_in_head_only, config_symlink,
    governance_and_config_change, hostile_config_at_explicit_base, hostile_config_at_merge_base,
    hostile_config_entry, hostile_config_parent, rename_pure, rules_union,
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

/// F5, R41: a lying entry at the config path of the merge base, or of `base`
/// when `--rules` is explicit, fails closed too, as it does for the rules commit
/// (R34). An unreadable config must not silently change governance.
#[test]
fn a_lying_entry_at_the_merge_base_config_fails_closed() {
    let s = hostile_config_at_merge_base();
    match build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()) {
        Err(Error::Git(m)) => assert!(m.contains("a tree, not a blob"), "{m}"),
        other => panic!("expected Error::Git, got {other:?}"),
    }
}

#[test]
fn a_lying_entry_at_the_explicit_base_config_fails_closed() {
    let (s, rules) = hostile_config_at_explicit_base();
    match build_model(
        s.repo.path(),
        &s.base,
        &s.head,
        Some(&rules),
        &Options::default(),
    ) {
        Err(Error::Git(m)) => assert!(m.contains("a tree, not a blob"), "{m}"),
        other => panic!("expected Error::Git, got {other:?}"),
    }
}

// ---- I4: the rules come from the base, never from head or the work tree ----
//
// These pin the behavior the rule sources already give (R41). They pass when
// they are written: the reader in `model/rules.rs` was tested first, with its
// own unit tests, and these state the invariant through the whole model.

const CONFIG: &str = ".review-tool/config.toml";

/// The tier and flags of the one file at `path`, which must have hunks.
fn class_of(m: &Model, path: &str) -> (Tier, Vec<Flag>) {
    let file = m
        .files
        .iter()
        .position(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
        .unwrap_or_else(|| panic!("no file {path}"));
    let mut hunks = m.hunks.iter().filter(|h| h.file == file);
    let first = hunks.next().unwrap_or_else(|| panic!("no hunk for {path}"));
    for h in hunks {
        assert_eq!((h.tier, &h.flags), (first.tier, &first.flags), "{path}");
    }
    (first.tier, first.flags.clone())
}

#[test]
fn i4_head_config_is_ignored() {
    // The config exists only in head (and in the work tree): it raises `src/**`
    // to t0, and it must not apply.
    let s = config_in_head_only();
    let m = model(&s, None);
    assert_eq!(m.config.source, "builtin");
    assert_eq!(m.config.oid, None);
    assert_eq!(class_of(&m, "src/a.rs"), (Tier::T2, vec![]));
}

#[test]
fn i4_base_config_is_used() {
    let s = governance_and_config_change();
    let m = model(&s, None);
    assert_eq!(m.config.source, "rules");
    assert_eq!(class_of(&m, "lib/a.rs"), (Tier::T1, vec![]));
    // The head config lowers `gen/**`, and no file there changes: it is not read.
    assert_eq!(m.rules.oids, std::slice::from_ref(&s.base));
}

#[test]
fn i4_a_head_change_to_the_config_path_is_flagged() {
    let m = model(&governance_and_config_change(), None);
    assert_eq!(class_of(&m, CONFIG), (Tier::T0, vec![Flag::RulesChanged]));
    // Every hunk of the file has the flag, not only the first.
    let file = m
        .files
        .iter()
        .position(|f| f.new_path.as_deref() == Some(CONFIG))
        .expect("the config changed");
    assert!(m.hunks.iter().filter(|h| h.file == file).count() >= 1);
    assert!(
        m.hunks
            .iter()
            .filter(|h| h.file == file)
            .all(|h| h.tier == Tier::T0 && h.flags.contains(&Flag::RulesChanged))
    );
    // Whatever the head config says, the file is flagged: here it lowers a path.
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG, b"version = 1\n");
    repo.write("a.txt", b"one\n");
    let base = repo.commit("base");
    repo.write(CONFIG, b"version = 1\n[tiers]\nt3 = [\"AGENTS.md\"]\n");
    let head = repo.commit("head edits the config");
    let m = model(&Scenario { repo, base, head }, None);
    assert_eq!(class_of(&m, CONFIG), (Tier::T0, vec![Flag::RulesChanged]));
}

#[test]
fn i4_union_only_adds() {
    let mut s = rules_union();
    // Without --rules: `base` (t0 new/**) and the merge base (t0 old/**).
    let m = model(&s, None);
    assert_eq!(class_of(&m, "new/a.txt").0, Tier::T0);
    assert_eq!(class_of(&m, "old/a.txt").0, Tier::T0);
    assert_eq!(
        class_of(&m, "trunk/a.txt").0,
        Tier::T2,
        "trunk is not a source"
    );
    assert_eq!(class_of(&m, "other/a.txt").0, Tier::T2);
    // With --rules trunk: trunk/**, plus the merge base's and base's t0 globs.
    let m = model(&s, Some("trunk"));
    for dir in ["trunk", "old", "new"] {
        assert_eq!(class_of(&m, &format!("{dir}/a.txt")).0, Tier::T0, "{dir}");
    }
    assert_eq!(class_of(&m, "other/a.txt").0, Tier::T2);
    let _ = rev(&mut s, "trunk");
}

#[test]
fn i4_a_base_config_cannot_remove_a_builtin_t0_path() {
    // A config that lowers every built-in governance path, in every list.
    let config = b"version = 1\n[tiers]\nt1 = [\"AGENTS.md\"]\nt2 = [\"CLAUDE.md\", \"**/.claude/**\"]\nt3 = [\".github/workflows/**\", \"Cargo.lock\"]\n";
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG, config);
    for p in [
        "AGENTS.md",
        "CLAUDE.md",
        ".claude/x.md",
        ".github/workflows/ci.yml",
        "Cargo.lock",
    ] {
        repo.write(p, b"one\n");
    }
    let base = repo.commit("base");
    for p in [
        "AGENTS.md",
        "CLAUDE.md",
        ".claude/x.md",
        ".github/workflows/ci.yml",
        "Cargo.lock",
    ] {
        repo.write(p, b"one\ntwo\n");
    }
    let head = repo.commit("head");
    let m = model(&Scenario { repo, base, head }, None);
    assert_eq!(m.config.error, None, "the config is valid and applied");
    for p in [
        "AGENTS.md",
        "CLAUDE.md",
        ".claude/x.md",
        ".github/workflows/ci.yml",
    ] {
        assert_eq!(class_of(&m, p).0, Tier::T0, "{p}");
    }
    // A lockfile is not a governance path: the config may lower it.
    assert_eq!(class_of(&m, "Cargo.lock").0, Tier::T3);
}
