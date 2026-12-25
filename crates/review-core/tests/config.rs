//! Tests for the rules config and the tiers (ADR 0005, ADR 0020).

use review_core::{RuleSet, Tier};

/// One example path for each bullet of ADR 0005's top tier, and for each path
/// ADR 0005's Update note adds (composite actions, dependabot and renovate
/// config). Fixtures are synthetic.
#[test]
fn builtin_covers_every_t0_path() {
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
        ".github/CODEOWNERS",
        ".github/actions/setup/action.yml",
        ".github/dependabot.yml",
        "renovate.json",
        ".github/renovate.json",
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

// ---- parse, validate and match (ADR 0020, R39 to R42) ----

use std::time::Duration;

use review_core::ConfigError;

/// A config with one tier line and nothing else.
fn tier_line(tier: &str, globs: &[&str]) -> String {
    let list: Vec<String> = globs.iter().map(|g| format!("'{g}'")).collect();
    format!("version = 1\n[tiers]\n{tier} = [{}]\n", list.join(", "))
}

fn parse(text: &str) -> Result<RuleSet, ConfigError> {
    RuleSet::parse(text.as_bytes())
}

fn tier(rules: &RuleSet, path: &str) -> Tier {
    rules.tier_of(path.as_bytes())
}

#[test]
fn parse_accepts_the_documented_schema() {
    let rules = parse(
        r#"
version = 1
generated = ["gen/**", "*.pb.go"]

[tiers]
t0 = ["secrets/**"]
t1 = ["lib/**"]
t2 = ["tools/**"]
t3 = ["vendor/**"]

[[governs]]
doc = "docs/guide.md"
paths = ["lib/**", "bin/*.sh"]

[[governs]]
doc = "docs/other.md"
paths = []
"#,
    )
    .expect("the documented schema parses");
    assert_eq!(tier(&rules, "secrets/a"), Tier::T0);
    assert_eq!(tier(&rules, "lib/a.rs"), Tier::T1);
    assert_eq!(tier(&rules, "tools/a.rs"), Tier::T2);
    assert_eq!(tier(&rules, "vendor/a.rs"), Tier::T3);
    assert!(rules.is_generated(b"gen/x.rs"));
    assert!(rules.is_generated(b"deep/api.pb.go"));
    assert!(!rules.is_generated(b"lib/a.rs"));
    assert_eq!(
        rules.governs(),
        &[
            (
                "docs/guide.md".to_string(),
                vec!["lib/**".to_string(), "bin/*.sh".to_string()]
            ),
            ("docs/other.md".to_string(), vec![]),
        ]
    );
}

#[test]
fn a_config_with_only_a_version_parses_and_changes_nothing() {
    let rules = parse("version = 1\n").expect("version only");
    assert_eq!(tier(&rules, "src/a.rs"), Tier::T2);
    assert_eq!(tier(&rules, "AGENTS.md"), Tier::T0);
    assert!(rules.governs().is_empty());
}

#[test]
fn unknown_top_level_key_is_unknown_key() {
    assert_eq!(
        parse("version = 1\nowner = 'x'\n").err(),
        Some(ConfigError::UnknownKey)
    );
}

#[test]
fn unknown_key_in_tiers_and_governs_is_unknown_key() {
    assert_eq!(
        parse("version = 1\n[tiers]\nt4 = ['a']\n").err(),
        Some(ConfigError::UnknownKey)
    );
    assert_eq!(
        parse("version = 1\n[[governs]]\ndoc = 'a.md'\npaths = []\nnote = 'x'\n").err(),
        Some(ConfigError::UnknownKey)
    );
}

#[test]
fn version_2_is_unknown_version() {
    assert_eq!(
        parse("version = 2\n").err(),
        Some(ConfigError::UnknownVersion)
    );
    assert_eq!(
        parse("version = 0\n").err(),
        Some(ConfigError::UnknownVersion)
    );
}

/// The version is checked before the keys: a file from a newer format is
/// reported as that, and not as a pile of unknown keys.
#[test]
fn a_bad_version_with_an_unknown_key_is_unknown_version() {
    assert_eq!(
        parse("version = 2\nowner = 'x'\n[tiers]\nt9 = []\n").err(),
        Some(ConfigError::UnknownVersion)
    );
}

#[test]
fn a_version_that_is_not_an_integer_is_parse_error() {
    for text in [
        "version = '1'\n",
        "version = 1.0\n",
        "version = true\n",
        "version = [1]\n",
    ] {
        assert_eq!(parse(text).err(), Some(ConfigError::Parse), "{text}");
    }
}

#[test]
fn missing_version_is_parse_error() {
    assert_eq!(
        parse("[tiers]\nt0 = ['a']\n").err(),
        Some(ConfigError::Parse)
    );
    assert_eq!(parse("").err(), Some(ConfigError::Parse));
}

#[test]
fn toml_syntax_error_is_parse_error() {
    for bytes in [
        &b"version = \n"[..],
        b"version = 1\n[tiers\n",
        b"version = 1\nversion = 1\n",
        b"version = 1\n[tiers]\nt0 = 'not an array'\n",
        b"version = 1\n[tiers]\nt0 = [1, 2]\n",
        b"version = 1\n[[governs]]\ndoc = 'a'\n",
        b"version = 1\n\xff\xfe\n",
    ] {
        assert_eq!(
            RuleSet::parse(bytes).err(),
            Some(ConfigError::Parse),
            "{bytes:?}"
        );
    }
}

/// Hostile TOML: very deep nesting must end in an error, not in a stack
/// overflow, and take no time.
#[test]
fn deeply_nested_toml_is_a_parse_error_and_fast() {
    review_testkit::with_timeout(Duration::from_secs(5), "deep toml", || {
        let deep = format!(
            "version = 1\nx = {}{}\n",
            "[".repeat(100_000),
            "]".repeat(100_000)
        );
        assert_eq!(
            RuleSet::parse(deep.as_bytes()).err(),
            Some(ConfigError::Parse)
        );
        let tables = format!("version = 1\n{}\n", "[a]\n".repeat(50_000));
        assert!(RuleSet::parse(tables.as_bytes()).is_err());
        let inline = format!(
            "version = 1\nx = {}1{}\n",
            "{a=".repeat(50_000),
            "}".repeat(50_000)
        );
        assert!(RuleSet::parse(inline.as_bytes()).is_err());
    });
}

#[test]
fn negated_glob_is_negated_glob() {
    for text in [
        tier_line("t0", &["!a"]),
        tier_line("t3", &["ok", "!vendor/**"]),
        "version = 1\ngenerated = ['!gen/**']\n".to_string(),
        "version = 1\n[[governs]]\ndoc = 'a.md'\npaths = ['!x']\n".to_string(),
    ] {
        assert_eq!(parse(&text).err(), Some(ConfigError::NegatedGlob), "{text}");
    }
}

#[test]
fn an_empty_blank_or_directory_glob_is_invalid_glob() {
    for glob in ["", "   ", "docs/"] {
        assert_eq!(
            parse(&tier_line("t1", &[glob])).err(),
            Some(ConfigError::InvalidGlob),
            "{glob:?}"
        );
    }
}

#[test]
fn a_config_cannot_lower_a_builtin_t0_path() {
    let rules = parse(&tier_line(
        "t3",
        &["Cargo.toml", "docs/adr/**", "AGENTS.md", "gen/**"],
    ))
    .expect("parses");
    assert_eq!(
        tier(&rules, "gen/x.rs"),
        Tier::T3,
        "the config itself is applied"
    );
    assert_eq!(tier(&rules, "Cargo.toml"), Tier::T0);
    assert_eq!(tier(&rules, "docs/adr/0001-x.md"), Tier::T0);
    assert_eq!(tier(&rules, "sub/AGENTS.md"), Tier::T0);
    // t2 and t1 cannot lower it either.
    let rules = parse(&tier_line("t2", &["Cargo.toml"])).expect("parses");
    assert_eq!(tier(&rules, "Cargo.toml"), Tier::T0);
}

#[test]
fn a_config_can_lower_an_unmatched_path() {
    let rules = parse(&tier_line("t3", &["gen/**"])).expect("parses");
    assert_eq!(tier(&rules, "gen/x.rs"), Tier::T3);
    assert_eq!(tier(&rules, "src/x.rs"), Tier::T2);
}

#[test]
fn a_config_can_raise_any_path() {
    let rules = parse(&tier_line("t1", &["Cargo.lock", "src/**"])).expect("parses");
    assert_eq!(
        tier(&rules, "Cargo.lock"),
        Tier::T1,
        "a built-in t3 is raised"
    );
    assert_eq!(tier(&rules, "src/a.rs"), Tier::T1);
    let rules = parse(&tier_line("t0", &["src/**"])).expect("parses");
    assert_eq!(tier(&rules, "src/a.rs"), Tier::T0);
}

#[test]
fn highest_tier_wins() {
    let rules = parse(
        "version = 1\n[tiers]\nt3 = ['both/**']\nt1 = ['both/**', 'some/*.rs']\nt2 = ['some/**']\n",
    )
    .expect("parses");
    assert_eq!(tier(&rules, "both/a"), Tier::T1);
    assert_eq!(tier(&rules, "some/a.rs"), Tier::T1);
    assert_eq!(tier(&rules, "some/a.txt"), Tier::T2);
    // The order of the tiers in the file does not matter.
    let rules = parse("version = 1\n[tiers]\nt1 = ['x/**']\nt0 = ['x/**']\n").expect("parses");
    assert_eq!(tier(&rules, "x/a"), Tier::T0);
}

#[test]
fn tiers_order_t0_highest() {
    assert!(Tier::T0 < Tier::T1 && Tier::T1 < Tier::T2 && Tier::T2 < Tier::T3);
    assert_eq!(Tier::T0.min(Tier::T3), Tier::T0);
    assert_eq!(
        serde_json::to_string(&[Tier::T0, Tier::T1, Tier::T2, Tier::T3]).unwrap(),
        r#"["t0","t1","t2","t3"]"#
    );
}

#[test]
fn a_glob_without_slash_matches_any_depth() {
    let rules = parse(&tier_line("t1", &["*.snap", "notes.txt"])).expect("parses");
    for path in [
        "a.snap",
        "x/a.snap",
        "x/y/z/a.snap",
        "notes.txt",
        "d/notes.txt",
    ] {
        assert_eq!(tier(&rules, path), Tier::T1, "{path}");
    }
    assert_eq!(tier(&rules, "a.snap.bak"), Tier::T2);
    assert_eq!(tier(&rules, "my-notes.txt"), Tier::T2);
}

#[test]
fn a_glob_with_a_slash_is_anchored_at_the_root() {
    let rules = parse(&tier_line("t1", &["lib/*.rs", "/top.txt"])).expect("parses");
    assert_eq!(tier(&rules, "lib/a.rs"), Tier::T1);
    assert_eq!(tier(&rules, "x/lib/a.rs"), Tier::T2);
    // `*` does not cross a slash.
    assert_eq!(tier(&rules, "lib/deep/a.rs"), Tier::T2);
    assert_eq!(tier(&rules, "top.txt"), Tier::T1);
    assert_eq!(tier(&rules, "x/top.txt"), Tier::T2);
}

#[test]
fn double_star_matches_across_directories() {
    let rules = parse(&tier_line("t1", &["lib/**", "a/**/z.rs", "**/gen/*.go"])).expect("parses");
    for path in [
        "lib/a.rs",
        "lib/x/y/z.rs",
        "a/z.rs",
        "a/b/c/z.rs",
        "gen/a.go",
        "p/q/gen/a.go",
    ] {
        assert_eq!(tier(&rules, path), Tier::T1, "{path}");
    }
    assert_eq!(tier(&rules, "libx/a.rs"), Tier::T2);
    assert_eq!(tier(&rules, "a/b/z.rs.bak"), Tier::T2);
    assert_eq!(tier(&rules, "gen/x/a.go"), Tier::T2);
}

/// A glob from a config file keeps its spelling: the user chose it.
#[test]
fn case_is_significant_for_config_globs() {
    let rules = parse(&tier_line("t1", &["Docs/**", "README.md"])).expect("parses");
    assert_eq!(tier(&rules, "Docs/a"), Tier::T1);
    assert_eq!(tier(&rules, "docs/a"), Tier::T2);
    assert_eq!(tier(&rules, "x/README.md"), Tier::T1);
    assert_eq!(tier(&rules, "x/readme.md"), Tier::T2);
}

/// On a case-insensitive checkout (macOS, Windows) `agents.md` is the same
/// file as `AGENTS.md`, so a head could add the governance file under another
/// case. The built-in t0 globs match with ASCII case folded (ADR 0020, R40).
#[test]
fn builtin_t0_matches_any_case() {
    for rules in [RuleSet::builtin(), &parse("version = 1\n").expect("parses")] {
        for path in [
            "agents.md",
            "Agents.MD",
            "Cargo.TOML",
            ".GitHub/Workflows/ci.yml",
            "docs/ADR/0001.md",
            "sub/claude.MD",
            ".REVIEW-TOOL/config.toml",
            "pkg/.Claude/skills/a",
            ".GITHUB/Actions/x/action.yml",
        ] {
            assert_eq!(tier(rules, path), Tier::T0, "{path}");
        }
    }
}

/// The fold is for the built-in t0 floor only. A config glob and the built-in
/// lockfile names (t3) are case-sensitive, and a near miss is not t0.
#[test]
fn config_globs_stay_case_sensitive() {
    let rules = parse(&tier_line("t1", &["Gen/**"])).expect("parses");
    assert_eq!(tier(&rules, "Gen/a"), Tier::T1);
    assert_eq!(tier(&rules, "gen/a"), Tier::T2);
    assert_eq!(tier(&rules, "GEN/a"), Tier::T2);
    // A config t0 glob does not fold either.
    let rules = parse(&tier_line("t0", &["Secrets/**"])).expect("parses");
    assert_eq!(tier(&rules, "Secrets/a"), Tier::T0);
    assert_eq!(tier(&rules, "secrets/a"), Tier::T2);
    // The lockfile names are built-in t3 and stay case-sensitive.
    assert_eq!(tier(&rules, "Cargo.lock"), Tier::T3);
    assert_eq!(tier(&rules, "cargo.lock"), Tier::T2);
    assert_eq!(tier(&rules, "x/Package-Lock.json"), Tier::T2);
    // A name that only looks like a t0 one is not.
    assert_eq!(tier(&rules, "agentsXmd"), Tier::T2);
    assert_eq!(tier(&rules, "docs/adrs/a.md"), Tier::T2);
}

/// A path is bytes, not text. A name that is not UTF-8 matches by its bytes.
#[test]
fn a_path_that_is_not_utf8_is_matched_by_its_bytes() {
    let rules = parse(&tier_line("t1", &["raw/*.bin"])).expect("parses");
    assert_eq!(rules.tier_of(b"raw/\xff\xfe.bin"), Tier::T1);
    assert_eq!(rules.tier_of(b"x/\xff/AGENTS.md"), Tier::T0);
    assert_eq!(rules.tier_of(b""), Tier::T2);
    assert_eq!(
        rules.tier_of(b"//AGENTS.md"),
        Tier::T0,
        "a leading slash is not a way out"
    );
}

fn numbered(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("g{i}/**")).collect()
}

fn config_with(globs: &[String]) -> String {
    let refs: Vec<&str> = globs.iter().map(String::as_str).collect();
    tier_line("t1", &refs)
}

#[test]
fn too_many_globs() {
    assert_eq!(
        parse(&config_with(&numbered(2049))).err(),
        Some(ConfigError::TooManyGlobs)
    );
    // The bound is on the count in the file, so 2048 is fine.
    let rules = parse(&config_with(&numbered(2048))).expect("2048 globs parse");
    assert_eq!(tier(&rules, "g2047/a"), Tier::T1);
    assert_eq!(tier(&rules, "g0/a"), Tier::T1);
}

/// The count is over every list: tiers, `generated` and the `governs` paths.
#[test]
fn the_glob_count_covers_every_list() {
    let third = numbered(683);
    let list = |g: &[String]| {
        g.iter()
            .map(|x| format!("'{x}'"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let text = format!(
        "version = 1\ngenerated = [{0}]\n[tiers]\nt1 = [{0}]\nt3 = [{0}]\n[[governs]]\ndoc = 'a.md'\npaths = [{0}]\n",
        list(&third)
    );
    assert_eq!(
        parse(&text).err(),
        Some(ConfigError::TooManyGlobs),
        "2732 globs"
    );
}

/// The count check comes first: a config with too many globs is refused
/// without compiling them, even if one is also invalid.
#[test]
fn too_many_globs_is_reported_before_a_bad_glob() {
    let mut globs = numbered(2049);
    globs.push("!bad".to_string());
    assert_eq!(
        parse(&config_with(&globs)).err(),
        Some(ConfigError::TooManyGlobs)
    );
}

#[test]
fn glob_over_256_bytes_is_invalid_glob() {
    let ok = format!("{}/**", "d".repeat(253));
    assert_eq!(ok.len(), 256);
    assert!(
        parse(&tier_line("t1", &[&ok])).is_ok(),
        "256 bytes is allowed"
    );
    let long = format!("{}/**", "d".repeat(254));
    assert_eq!(
        parse(&tier_line("t1", &[&long])).err(),
        Some(ConfigError::InvalidGlob)
    );
    let long_doc = format!(
        "version = 1\n[[governs]]\ndoc = '{}'\npaths = []\n",
        "d".repeat(257)
    );
    assert_eq!(parse(&long_doc).err(), Some(ConfigError::InvalidGlob));
}

#[test]
fn glob_with_nine_wildcards_is_invalid_glob() {
    assert!(
        parse(&tier_line("t1", &["*a*a*a*a*a*a*a*a"])).is_ok(),
        "8 wildcards are allowed"
    );
    assert_eq!(
        parse(&tier_line("t1", &["*a*a*a*a*a*a*a*a*"])).err(),
        Some(ConfigError::InvalidGlob)
    );
    // `?` and `[` count, and `**` counts as two.
    assert_eq!(
        parse(&tier_line("t1", &["??????????"])).err(),
        Some(ConfigError::InvalidGlob)
    );
    assert_eq!(
        parse(&tier_line("t1", &["[a][b][c][d][e]****"])).err(),
        Some(ConfigError::InvalidGlob)
    );
    assert!(
        parse(&tier_line("t1", &["**/**/**/**/x"])).is_ok(),
        "four `**` are eight"
    );
    assert_eq!(
        parse(&tier_line("t1", &["**/**/**/**/**/x"])).err(),
        Some(ConfigError::InvalidGlob)
    );
}

#[test]
fn union_t0_adds_only_t0() {
    let mut base = parse(&tier_line("t1", &["lib/**"])).expect("base");
    let other = parse(
        "version = 1\ngenerated = ['gen/**']\n[tiers]\nt0 = ['old/**']\nt1 = ['mid/**']\nt2 = ['two/**']\nt3 = ['lib/**', 'low/**']\n\
         [[governs]]\ndoc = 'x.md'\npaths = ['y/**']\n",
    )
    .expect("other");
    base.union_t0(&other);
    assert_eq!(tier(&base, "old/a"), Tier::T0, "the t0 glob is added");
    assert_eq!(tier(&base, "mid/a"), Tier::T2, "t1 is not");
    assert_eq!(tier(&base, "two/a"), Tier::T2, "t2 is not");
    assert_eq!(tier(&base, "low/a"), Tier::T2, "t3 is not");
    assert_eq!(
        tier(&base, "lib/a"),
        Tier::T1,
        "a t3 glob does not lower a t1 glob"
    );
    assert!(!base.is_generated(b"gen/a"), "generated is not added");
    assert!(base.governs().is_empty(), "governs is not added");
}

#[test]
fn union_t0_does_not_add_what_the_other_took_from_the_builtins() {
    // `other` is the built-ins plus its config. Only its own t0 globs come in:
    // not the built-ins it carries, and nothing it lowers or raises beyond t0.
    let builtin = RuleSet::builtin();
    let mut base = builtin.clone();
    let other =
        parse("version = 1\n[tiers]\nt0 = ['extra/**']\nt3 = ['Cargo.toml']\n").expect("other");
    base.union_t0(&other);
    assert_eq!(tier(&base, "extra/a"), Tier::T0, "the t0 glob is added");
    assert_eq!(tier(&base, "Cargo.toml"), Tier::T0);
    assert_eq!(tier(&base, "src/a.rs"), Tier::T2);
    // The work is the built-ins' plus the one new glob: `extra/**` has two
    // wildcards, so its factor is 3. The built-ins are not counted twice.
    for len in [0usize, 9, 60] {
        assert_eq!(
            base.work_units(len),
            builtin.work_units(len) + 3 * (len as u64 + 1),
            "{len}"
        );
    }
    // The same union again changes nothing.
    let once = base.work_units(60);
    base.union_t0(&other);
    assert_eq!(base.work_units(60), once);
}

/// A merge base with the same config as `base` is the usual case: it must not
/// charge the same globs a second time (F7).
#[test]
fn union_t0_of_the_same_config_adds_nothing() {
    let cfg = "version = 1\n[tiers]\nt0 = ['old/**', 'Special.md']\nt1 = ['lib/**']\n";
    let mut base = parse(cfg).expect("base");
    let before = base.work_units(60);
    base.union_t0(&parse(cfg).expect("same"));
    assert_eq!(base.work_units(60), before);
    assert_eq!(tier(&base, "old/a"), Tier::T0);
    // A different glob text is added, a repeat of it is not, even within one config.
    base.union_t0(&parse("version = 1\n[tiers]\nt0 = ['new/**', 'new/**']\n").expect("other"));
    assert_eq!(base.work_units(60), before + 3 * 61);
    // A t0 glob that a base config holds in a lower tier is still added: it raises.
    let mut base = parse("version = 1\n[tiers]\nt1 = ['lib/**']\n").expect("base");
    base.union_t0(&parse("version = 1\n[tiers]\nt0 = ['lib/**']\n").expect("other"));
    assert_eq!(tier(&base, "lib/a"), Tier::T0);
}

/// The built-in file passes the same checks a config does.
#[test]
fn builtin_toml_passes_the_config_checks() {
    let text = include_bytes!("../src/builtin.toml");
    let rules = RuleSet::parse(text).expect("builtin.toml is a valid config");
    assert_eq!(tier(&rules, "AGENTS.md"), Tier::T0);
    assert_eq!(tier(&rules, "Cargo.lock"), Tier::T3);
    assert_eq!(tier(&rules, "src/lib.rs"), Tier::T2);
}

// ---- hostile globs: matching time ----
//
// gix-glob 0.30's wildmatch is git's, with a recursion limit of 64 and the
// abort-all pruning, so it is not exponential at the bounds of ADR 0020. The
// time still grows with the path length and with the number of `**`. The
// limits below are at least five times the time measured on the development
// machine (see the PR for the numbers).

/// Eight `*` against a 4,096-byte path of `a`s. Plan, Task 3.
#[test]
fn matching_a_pathological_glob_is_fast() {
    review_testkit::with_timeout(Duration::from_secs(5), "eight stars", || {
        let rules = parse(&tier_line("t1", &["*a*a*a*a*a*a*a*a"])).expect("parses");
        let path = "a".repeat(4096);
        assert_eq!(
            tier(&rules, &path),
            Tier::T1,
            "the glob matches, after all that work"
        );
        let miss = format!("{}b", "a".repeat(4095));
        let rules = parse(&tier_line("t1", &["*a*a*a*a*a*a*a?c", "**"])).expect("parses");
        assert_eq!(tier(&rules, &miss), Tier::T1);
    });
}

/// The slowest shape found by a search over globs of at most eight wildcards:
/// four `**` groups against a path of 2,048 one-letter directories.
#[test]
fn matching_nested_double_stars_on_a_deep_path_is_fast() {
    review_testkit::with_timeout(Duration::from_secs(10), "nested double stars", || {
        let rules = parse(&tier_line("t1", &["**/a/**/a/**/a/**/b", "**/a"])).expect("parses");
        let path = "a/".repeat(2047) + "a";
        assert_eq!(path.len(), 4095);
        assert_eq!(
            tier(&rules, &path),
            Tier::T1,
            "`**/a` matches after the other misses"
        );
    });
}

/// The most a config can ask of one path: 2,048 globs of the slowest shape.
/// The bound that matters is this one times the number of files, and the
/// engine does not bound that product (see the PR).
#[test]
fn a_config_full_of_hostile_globs_matches_one_path_in_bounded_time() {
    review_testkit::with_timeout(Duration::from_secs(30), "2048 hostile globs", || {
        let mut globs: Vec<String> = (0..2047)
            .map(|i| format!("**/a/**/a/**/a/**/b{i}"))
            .collect();
        globs.push("**/a".to_string());
        let rules = parse(&config_with(&globs)).expect("parses");
        let path = "a/".repeat(2047) + "a";
        assert_eq!(tier(&rules, &path), Tier::T1);
    });
}

/// A config as large as the default blob cap, mostly comments, parses in time.
#[test]
fn a_config_at_the_blob_cap_is_parsed_in_bounded_time() {
    review_testkit::with_timeout(Duration::from_secs(10), "1 MiB config", || {
        let mut text = String::from("version = 1\n");
        while text.len() < 1024 * 1024 {
            text.push_str("# padding padding padding padding padding padding padding padding\n");
        }
        let rules = parse(&text).expect("comments parse");
        assert_eq!(tier(&rules, "src/a.rs"), Tier::T2);
        // And one that is all keys: too many globs, refused after the parse.
        let globs = numbered(30_000);
        assert_eq!(
            parse(&config_with(&globs)).err(),
            Some(ConfigError::TooManyGlobs)
        );
    });
}

// ---- the glob work meter (R44) ----

use review_core::WorkMeter;

/// A glob costs `(wildcards + 1) * (path_len + 1)` units for each path, and
/// the rule set's charge is the sum over its globs.
#[test]
fn work_units_is_wildcards_plus_one_times_path_length_plus_one() {
    let builtin = RuleSet::builtin();
    for len in [0usize, 1, 60, 4095] {
        let base = builtin.work_units(len);
        assert!(base > 0, "the built-ins cost something");
        // One literal glob adds one times (len + 1): a literal is not free.
        let literal = parse(&tier_line("t1", &["x.txt"])).expect("parses");
        assert_eq!(
            literal.work_units(len) - base,
            (len as u64 + 1),
            "literal, {len}"
        );
        // Three wildcards (`*`, `?`, `[`) add four times (len + 1).
        let three = parse(&tier_line("t1", &["a*b?c[d]"])).expect("parses");
        assert_eq!(
            three.work_units(len) - base,
            4 * (len as u64 + 1),
            "three, {len}"
        );
        // `**` is two wildcards.
        let two = parse(&tier_line("t1", &["lib/**"])).expect("parses");
        assert_eq!(
            two.work_units(len) - base,
            3 * (len as u64 + 1),
            "double star, {len}"
        );
    }
    // Every list is charged: a `generated` glob is not evaluated by `tier_of`,
    // so it is not charged.
    let generated = parse("version = 1\ngenerated = ['gen/**']\n").expect("parses");
    assert_eq!(generated.work_units(10), builtin.work_units(10));
}

#[test]
fn work_units_saturates() {
    assert_eq!(RuleSet::builtin().work_units(usize::MAX), u64::MAX);
}

#[test]
fn a_charge_at_the_budget_passes_and_one_unit_more_trips() {
    let rules = RuleSet::builtin();
    let units = rules.work_units(b"src/lib.rs".len());
    let mut meter = WorkMeter::new(units);
    assert_eq!(rules.tier_of_metered(b"src/lib.rs", &mut meter), Tier::T2);
    assert!(!meter.spent());
    assert_eq!(meter.used(), units);
    // The same charge again would pass the budget.
    assert_eq!(rules.tier_of_metered(b"src/lib.rs", &mut meter), Tier::T0);
    assert!(meter.spent());
    assert_eq!(meter.used(), units, "a refused charge is not counted");
    // One unit less than a single charge trips at once.
    let mut meter = WorkMeter::new(units - 1);
    assert_eq!(rules.tier_of_metered(b"src/lib.rs", &mut meter), Tier::T0);
    assert!(meter.spent());
    assert_eq!(meter.used(), 0);
}

#[test]
fn a_spent_meter_gives_t0_to_every_later_path() {
    let rules = RuleSet::builtin();
    let mut meter = WorkMeter::new(rules.work_units(3));
    assert_eq!(rules.tier_of_metered(b"a.c", &mut meter), Tier::T2);
    // The second charge trips. A shorter path would have fit, and still gets T0.
    assert_eq!(
        rules.tier_of_metered(b"a/very/long/path/name.rs", &mut meter),
        Tier::T0
    );
    assert!(meter.spent());
    assert_eq!(rules.tier_of_metered(b"a", &mut meter), Tier::T0);
    assert_eq!(rules.tier_of_metered(b"Cargo.lock", &mut meter), Tier::T0);
}

#[test]
fn the_metered_tier_is_the_tier_when_the_budget_is_not_spent() {
    let rules = parse(&tier_line("t1", &["lib/**"])).expect("parses");
    let mut meter = WorkMeter::new(u64::MAX);
    for path in [
        "lib/a.rs",
        "AGENTS.md",
        "Cargo.lock",
        "src/a.rs",
        "x/CLAUDE.MD",
    ] {
        assert_eq!(
            rules.tier_of_metered(path.as_bytes(), &mut meter),
            rules.tier_of(path.as_bytes()),
            "{path}"
        );
    }
    assert!(!meter.spent());
}

// ---- filesystems that fold to ASCII (R40, F1) ----

/// APFS and NTFS fold more than ASCII case: `\u{17F}` (long s), `\u{212A}`
/// (Kelvin sign) and the `st` ligatures resolve to the ASCII file. So the
/// built-in t0 floor also matches the path with those characters mapped.
#[test]
fn builtin_t0_matches_what_a_filesystem_folds_to_ascii() {
    let rules = RuleSet::builtin();
    for path in [
        "\u{17F}ECURITY.md",
        "SECUR\u{131}TY.md",
        "Ma\u{212A}efile",
        "pyte\u{FB06}.ini",
        "CON\u{FB06}ITUTION.md",
        "AGENT\u{17F}.md",
        "docs/adr/\u{FB03}x.md",
        "docs/adr/\u{DF}",
        ".GITHUB/WORKFLOW\u{17F}/ci.yml",
        "\u{17F}ub/.claude/x",
    ] {
        assert_eq!(tier(rules, path), Tier::T0, "{path}");
    }
}

/// A path whose mapped form is only a look-alike is not t0: the map is not a
/// loose match.
#[test]
fn a_path_that_maps_to_a_lookalike_is_not_t0() {
    let rules = RuleSet::builtin();
    for path in [
        ".review-toolkit/x",
        ".review-tool\u{17F}/x",
        "\u{17F}ECURITY.mdx",
        "Ma\u{212A}efile2",
        "pyte\u{FB06}.ini.bak",
        "\u{e9}GENTS.md",
    ] {
        assert_eq!(tier(rules, path), Tier::T2, "{path}");
    }
}

/// Config globs and the lockfile names stay as written: a mapped path is not
/// matched against them (R40).
#[test]
fn the_ascii_map_is_for_the_builtin_t0_floor_only() {
    let rules = parse(&tier_line("t1", &["Gen/**"])).expect("parses");
    assert_eq!(tier(&rules, "Gen/a"), Tier::T1);
    assert_eq!(tier(&rules, "\u{17F}en/a"), Tier::T2);
    assert_eq!(tier(&rules, "Cargo.\u{17F}um"), Tier::T2);
    assert_eq!(tier(&rules, "Cargo.lock"), Tier::T3);
}

/// The mapped path is matched too, and so it is charged: the extra charge is
/// the folded built-in globs' factor times the mapped length plus one.
#[test]
fn a_mapped_path_is_charged_for_both_matchings() {
    let rules = RuleSet::builtin();
    // An ASCII path costs `work_units`, as before.
    for path in ["AGENTS.md", "src/a.rs", "/lead/slash.rs", ""] {
        let trimmed = path.trim_start_matches('/');
        assert_eq!(
            rules.path_units(path.as_bytes()),
            rules.work_units(trimmed.len()),
            "{path}"
        );
    }
    // The folded globs' factor, from a one-character path that maps to one byte.
    let long_s = "\u{17F}";
    let one = rules.path_units(long_s.as_bytes()) - rules.work_units(long_s.len());
    assert!(one > 0, "a mapped path costs more");
    assert_eq!(one % 2, 0, "the factor times (1 + 1)");
    let fold_factor = one / 2;
    // The rest follows the formula, for each shape of mapping.
    for (path, mapped_len) in [
        ("\u{17F}ECURITY.md", 11usize),
        ("Ma\u{212A}efile", 8),
        ("pyte\u{FB06}.ini", 10),
        ("\u{FB03}", 3),
        ("a/\u{1E9E}/b", 6),
    ] {
        assert_eq!(
            rules.path_units(path.as_bytes()),
            rules.work_units(path.len()) + fold_factor * (mapped_len as u64 + 1),
            "{path}"
        );
    }
    // And the meter takes the whole charge: a budget for the original path
    // alone trips, the full charge passes.
    let path = "\u{17F}ECURITY.md".as_bytes();
    let full = rules.path_units(path);
    let mut meter = WorkMeter::new(rules.work_units(path.len()));
    assert_eq!(rules.tier_of_metered(path, &mut meter), Tier::T0);
    assert!(meter.spent());
    let mut meter = WorkMeter::new(full);
    assert_eq!(rules.tier_of_metered(path, &mut meter), Tier::T0);
    assert!(!meter.spent(), "T0 because the mapped path matches");
    assert_eq!(meter.used(), full);
}

// ---- the shape of a `[[governs]]` doc and paths (M1.5 relies on it) ----

fn governs(doc: &str, paths: &str) -> Result<RuleSet, ConfigError> {
    parse(&format!(
        "version = 1\n[[governs]]\ndoc = '{doc}'\npaths = [{paths}]\n"
    ))
}

/// `doc` is a repo-relative path. An absolute path, or one with a `..`
/// component, names nothing in the repository and is `invalid_glob`.
#[test]
fn a_governs_doc_is_a_repo_relative_path() {
    for doc in ["../x.md", "/etc/x.md", "a/../b.md", "a/..", "..", "./../x"] {
        assert_eq!(
            governs(doc, "'src/**'").err(),
            Some(ConfigError::InvalidGlob),
            "{doc}"
        );
    }
    for doc in [
        "docs/x.md",
        "docs/x..y.md",
        "docs/..x",
        "..x/a.md",
        "AGENTS.md",
    ] {
        governs(doc, "'src/**'").unwrap_or_else(|e| panic!("{doc}: {e:?}"));
    }
}

/// A `..` component in a governed glob can match nothing either. A leading
/// slash anchors a glob at the root, as everywhere else, so it stays valid.
#[test]
fn a_governs_path_has_no_dotdot_component() {
    for path in ["'../x/**'", "'a/../b'", "'..'"] {
        assert_eq!(
            governs("a.md", path).err(),
            Some(ConfigError::InvalidGlob),
            "{path}"
        );
    }
    for path in ["'/lib/**'", "'lib/x..y'", "'..x/**'"] {
        governs("a.md", path).unwrap_or_else(|e| panic!("{path}: {e:?}"));
    }
}
