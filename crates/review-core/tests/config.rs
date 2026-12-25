//! Tests for the rules config and the tiers (ADR 0005, ADR 0020).

use review_core::{RuleSet, Tier};

/// One example path for each bullet of ADR 0005's top tier. Fixtures are synthetic.
#[test]
fn builtin_covers_every_adr_0005_path() {
    let rules = RuleSet::builtin();
    for path in [
        "CONSTITUTION.md",
        "sub/dir/CLAUDE.md",
        "docs/adr/0001-x.md",
        "docs/superpowers/specs/a.md",
        ".review-tool/config.toml",
        ".claude/settings.json",
        ".github/workflows/ci.yml",
        "Taskfile.yml",
        "deny.toml",
        "build.rs",
        ".gitattributes",
        "Cargo.toml",
        "requirements-dev.txt",
        "SECURITY.md",
        "policy/x.rego",
        "CODEOWNERS",
    ] {
        assert_eq!(rules.tier_of(path.as_bytes()), Tier::T0, "{path}");
    }
}

#[test]
fn unmatched_is_t2() {
    assert_eq!(RuleSet::builtin().tier_of(b"src/lib.rs"), Tier::T2);
}

#[test]
fn lockfiles_are_t3() {
    let rules = RuleSet::builtin();
    for path in ["Cargo.lock", "a/package-lock.json"] {
        assert_eq!(rules.tier_of(path.as_bytes()), Tier::T3, "{path}");
    }
}

/// The built-in file is valid: `RuleSet::builtin()` panics at runtime only if
/// this test would fail, so it cannot do so on repository data.
#[test]
fn builtin_parses() {
    // `builtin()` parses the compiled-in text once. Any path will do.
    let _ = RuleSet::builtin().tier_of(b"x");
}

/// ADR 0005 names nested agent instruction files, and a `.claude` or `.cursor`
/// directory below the root is one.
#[test]
fn nested_agent_config_dirs_are_t0() {
    let rules = RuleSet::builtin();
    for path in [
        ".claude/x",
        "pkg/.claude/skills/a/SKILL.md",
        ".cursor/rules/a.mdc",
        "a/b/.cursor/x",
        "crates/x/Cargo.toml",
        "crates/x/build.rs",
        ".cargo/config.toml",
        "sub/.cargo/config.toml",
    ] {
        assert_eq!(rules.tier_of(path.as_bytes()), Tier::T0, "{path}");
    }
    // A file name that only looks like one is not.
    assert_eq!(rules.tier_of(b"claude/x"), Tier::T2);
    assert_eq!(rules.tier_of(b"docs/CLAUDE.md.bak"), Tier::T2);
}
