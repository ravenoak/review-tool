//! Tests for tiers and flags on hunks (R40, R43, R44, ADR 0020).

use review_core::model::{Model, ModelHunk};
use review_core::{
    ChangeKind, ContentKind, Error, Flag, GLOB_WORK_EXCEEDED, Options, RuleSet, Tier, build_model,
};
use review_testkit::{
    GOVERNANCE_CONFIG_AT_BASE, RepoBuilder, Scenario, bad_config, governance_and_config_change,
    openable_scenarios, stack,
};

fn build_with(s: &Scenario, opts: &Options) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, opts)
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

fn build(s: &Scenario) -> Model {
    build_with(s, &Options::default())
}

fn hunks_of<'a>(m: &'a Model, path: &str) -> Vec<&'a ModelHunk> {
    let index = m
        .files
        .iter()
        .position(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
        .unwrap_or_else(|| panic!("no file {path:?} in {:?}", m.files));
    let found: Vec<_> = m.hunks.iter().filter(|h| h.file == index).collect();
    assert!(!found.is_empty(), "{path} has no hunk");
    found
}

/// The one tier and flag set of a file: every hunk of a file carries the same.
fn class_of(m: &Model, path: &str) -> (Tier, Vec<Flag>) {
    let hunks = hunks_of(m, path);
    let first = (hunks[0].tier, hunks[0].flags.clone());
    for h in &hunks {
        assert_eq!((h.tier, h.flags.clone()), first, "{path}");
    }
    first
}

const CONFIG: &str = ".review-tool/config.toml";

#[test]
fn every_hunk_has_a_tier_and_sorted_flags() {
    let mut seen = 0;
    for (name, s) in openable_scenarios() {
        if name == "unrelated" {
            continue;
        }
        let json: serde_json::Value =
            serde_json::from_str(&build(&s).to_json()).unwrap_or_else(|e| panic!("{name}: {e}"));
        for h in json["hunks"].as_array().expect("hunks") {
            assert!(
                ["t0", "t1", "t2", "t3"].contains(&h["tier"].as_str().unwrap()),
                "{name}"
            );
            let flags: Vec<&str> = h["flags"]
                .as_array()
                .unwrap_or_else(|| panic!("{name}: no flags in {h}"))
                .iter()
                .map(|f| f.as_str().unwrap())
                .collect();
            let mut sorted = flags.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(flags, sorted, "{name}: flags are sorted, without repeats");
        }
        // In the text, `tier` and `flags` follow `content_kind`, in this order
        // (a parsed value would sort the keys).
        let text = build(&s).to_json();
        let lines: Vec<&str> = text.lines().collect();
        let tiers: Vec<usize> = (0..lines.len())
            .filter(|&i| lines[i].trim_start().starts_with("\"tier\""))
            .collect();
        assert_eq!(
            tiers.len(),
            json["hunks"].as_array().unwrap().len(),
            "{name}"
        );
        for i in tiers {
            assert!(
                lines[i - 1].trim_start().starts_with("\"content_kind\""),
                "{name}"
            );
            assert!(lines[i + 1].trim_start().starts_with("\"flags\""), "{name}");
        }
        seen += 1;
    }
    assert!(seen >= 30, "{seen}");
    // And the values are the rules' (the base config raises lib/**).
    let m = build(&governance_and_config_change());
    assert_eq!(class_of(&m, "AGENTS.md"), (Tier::T0, vec![]));
    assert_eq!(class_of(&m, "lib/a.rs"), (Tier::T1, vec![]));
    assert_eq!(class_of(&m, "src/b.rs"), (Tier::T2, vec![]));
}

/// The JSON names are sorted by name because the variants are declared in name
/// order and `flags` is sorted by `Ord`. This pins the declaration order.
#[test]
fn flag_declaration_order_is_name_order() {
    let all = [
        Flag::Bidi,
        Flag::ClaimsGenerated,
        Flag::ConfigError,
        Flag::Control,
        Flag::LockfileNewSource,
        Flag::RulesChanged,
        Flag::ZeroWidth,
    ];
    let names: Vec<String> = all
        .iter()
        .map(|f| {
            serde_json::to_value(f)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
    assert!(all.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(names[2], "config_error");
    assert_eq!(names[5], "rules_changed");
}

/// A pure rename of the content in `from` to the path `to`, in one commit.
fn rename(from: &str, to: &str) -> Scenario {
    let mut repo = RepoBuilder::new();
    // A valid config, so that a rename of `.review-tool/config.toml` is not also
    // a config error.
    let text: String = "version = 1\n".to_owned()
        + &(0..12)
            .map(|i| format!("# rename line {i}\n"))
            .collect::<String>();
    repo.write(from, text.as_bytes());
    let base = repo.commit("base");
    repo.remove(from);
    repo.write(to, text.as_bytes());
    let head = repo.commit("rename");
    Scenario { repo, base, head }
}

#[test]
fn a_rename_takes_the_higher_tier() {
    // Into a top-tier path, and out of one: either way the hunk is t0.
    for (from, to) in [("src/x.rs", ".claude/x.rs"), (".claude/y.rs", "src/y.rs")] {
        let m = build(&rename(from, to));
        assert_eq!(m.files[0].status, "renamed", "{from} to {to}");
        assert_eq!(class_of(&m, to), (Tier::T0, vec![]), "{from} to {to}");
    }
    // Between two paths of one config tier: that tier. Lockfile t3 to unmatched t2.
    let m = build(&rename("old/Cargo.lock", "src/c.txt"));
    assert_eq!(class_of(&m, "src/c.txt").0, Tier::T2);
    let m = build(&rename("src/c.txt", "new/Cargo.lock"));
    assert_eq!(class_of(&m, "new/Cargo.lock").0, Tier::T2);
}

#[test]
fn a_change_under_review_tool_is_t0_and_rules_changed() {
    let m = build(&governance_and_config_change());
    assert_eq!(class_of(&m, CONFIG), (Tier::T0, vec![Flag::RulesChanged]));
    // The flag is on every hunk of the file, and on no other file.
    for path in ["AGENTS.md", "lib/a.rs", "src/b.rs"] {
        assert!(
            !class_of(&m, path).1.contains(&Flag::RulesChanged),
            "{path}"
        );
    }
}

#[test]
fn a_rename_out_of_review_tool_is_rules_changed() {
    let m = build(&rename(CONFIG, "elsewhere/config.toml"));
    assert_eq!(
        class_of(&m, "elsewhere/config.toml"),
        (Tier::T0, vec![Flag::RulesChanged])
    );
    // And into it.
    let m = build(&rename("elsewhere/new.toml", ".review-tool/new.toml"));
    assert_eq!(
        class_of(&m, ".review-tool/new.toml"),
        (Tier::T0, vec![Flag::RulesChanged])
    );
    // On a case-insensitive checkout `.REVIEW-TOOL` is the same directory.
    let m = build(&rename("src/a.toml", ".REVIEW-TOOL/a.toml"));
    assert_eq!(
        class_of(&m, ".REVIEW-TOOL/a.toml"),
        (Tier::T0, vec![Flag::RulesChanged])
    );
}

/// A file named `.review-tool` (a file where the directory is) is a change to
/// the rules too. A neighbor with a similar name is not.
#[test]
fn a_file_named_review_tool_is_rules_changed_and_a_lookalike_is_not() {
    let mut repo = RepoBuilder::new();
    repo.write(".review-tool", b"a file\n");
    repo.write(".review-toolkit/x", b"one\n");
    let base = repo.commit("base");
    repo.remove(".review-tool");
    repo.write(".review-tool/other.toml", b"version = 1\n");
    repo.write(".review-toolkit/x", b"one\ntwo\n");
    let head = repo.commit("replace the file by a directory");
    let m = build(&Scenario { repo, base, head });
    assert_eq!(
        class_of(&m, ".review-tool"),
        (Tier::T0, vec![Flag::RulesChanged])
    );
    assert_eq!(
        class_of(&m, ".review-tool/other.toml"),
        (Tier::T0, vec![Flag::RulesChanged])
    );
    assert_eq!(class_of(&m, ".review-toolkit/x"), (Tier::T2, vec![]));
}

#[test]
fn config_error_flags_every_hunk() {
    for code in review_testkit::BAD_CONFIG_CODES {
        let m = build(&bad_config(code));
        assert_eq!(m.config.error.as_deref(), Some(code));
        assert!(!m.hunks.is_empty());
        for h in &m.hunks {
            assert!(h.flags.contains(&Flag::ConfigError), "{code}: {h:?}");
        }
        // The built-in rules applied.
        assert_eq!(class_of(&m, "AGENTS.md").0, Tier::T0, "{code}");
        assert_eq!(class_of(&m, "lib/a.rs").0, Tier::T2, "{code}");
    }
    // The config file over the cap is a degraded classification too (R42).
    let opts = Options {
        max_blob_bytes: 30,
        ..Options::default()
    };
    let m = build_with(&stack(), &opts);
    assert_eq!(m.config.error, None);
    assert!(
        m.hunks.iter().all(|h| h.flags == [Flag::ConfigError]),
        "{:?}",
        m.hunks
    );
}

#[test]
fn no_flag_when_the_config_is_fine() {
    let m = build(&governance_and_config_change());
    assert_eq!(m.config.error, None);
    for h in &m.hunks {
        assert!(!h.flags.contains(&Flag::ConfigError), "{h:?}");
    }
    assert_eq!(m.config.source, "rules");
}

// ---- R44: the glob work budget ----

/// The rules the governance scenario classifies with: the built-ins and its
/// base config.
fn governance_rules() -> RuleSet {
    RuleSet::parse(GOVERNANCE_CONFIG_AT_BASE).expect("parses")
}

/// The units the three files that are charged cost, in file order. The config
/// file is under `.review-tool/`, so it is not charged: its tier is fixed.
fn units() -> [u64; 3] {
    let rules = governance_rules();
    ["AGENTS.md", "lib/a.rs", "src/b.rs"].map(|p| rules.work_units(p.len()))
}

fn work(max_glob_work: u64) -> Options {
    Options {
        max_glob_work,
        ..Options::default()
    }
}

#[test]
fn a_budget_exactly_spent_passes_and_one_unit_less_trips() {
    let s = governance_and_config_change();
    let [a, l, b] = units();
    assert!(a > 0 && l > 0 && b > 0, "the charges are positive");
    let total = a + l + b;
    // Exactly at the budget: nothing trips.
    let m = build_with(&s, &work(total));
    assert_eq!(m.config.error, None);
    assert_eq!(class_of(&m, "lib/a.rs"), (Tier::T1, vec![]));
    assert_eq!(class_of(&m, "src/b.rs"), (Tier::T2, vec![]));
    // One unit less: the last file trips.
    let m = build_with(&s, &work(total - 1));
    assert_eq!(m.config.error.as_deref(), Some(GLOB_WORK_EXCEEDED));
    assert_eq!(GLOB_WORK_EXCEEDED, "glob_work_exceeded");
    assert_eq!(
        class_of(&m, "src/b.rs"),
        (Tier::T0, vec![Flag::ConfigError])
    );
}

#[test]
fn a_budget_spent_mid_model_makes_the_later_files_t0_and_not_the_earlier() {
    let s = governance_and_config_change();
    let [a, l, _b] = units();
    // Enough for AGENTS.md, one unit short for lib/a.rs.
    let m = build_with(&s, &work(a + l - 1));
    assert_eq!(m.config.error.as_deref(), Some("glob_work_exceeded"));
    // Earlier files keep the tier their globs give; later ones, and the file
    // that tripped, are t0. Every hunk has the flag.
    assert_eq!(
        class_of(&m, CONFIG),
        (Tier::T0, vec![Flag::ConfigError, Flag::RulesChanged])
    );
    assert_eq!(
        class_of(&m, "AGENTS.md"),
        (Tier::T0, vec![Flag::ConfigError])
    );
    assert_eq!(
        class_of(&m, "lib/a.rs"),
        (Tier::T0, vec![Flag::ConfigError])
    );
    assert_eq!(
        class_of(&m, "src/b.rs"),
        (Tier::T0, vec![Flag::ConfigError])
    );
    // A budget that spends on the last file only leaves the middle one alone.
    let m = build_with(&s, &work(a + l));
    assert_eq!(
        class_of(&m, "lib/a.rs"),
        (Tier::T1, vec![Flag::ConfigError])
    );
    assert_eq!(
        class_of(&m, "src/b.rs"),
        (Tier::T0, vec![Flag::ConfigError])
    );
}

/// The old and the new path are both charged. A rename of a long path costs the
/// sum of the two, so a budget for one of them trips.
#[test]
fn a_rename_charges_both_paths() {
    let from = "aaaa/bbbb/cccc/dddd/old_name.txt";
    let to = "eeee/ffff/gggg/new_name_is_longer.txt";
    let s = rename(from, to);
    let rules = RuleSet::builtin();
    let (old, new) = (rules.work_units(from.len()), rules.work_units(to.len()));
    let m = build_with(&s, &work(old + new));
    assert_eq!(m.config.error, None);
    let m = build_with(&s, &work(old + new - 1));
    assert_eq!(m.config.error.as_deref(), Some(GLOB_WORK_EXCEEDED));
    // Enough for the new path alone, not for both.
    let m = build_with(&s, &work(new));
    assert_eq!(m.config.error.as_deref(), Some(GLOB_WORK_EXCEEDED));
}

/// F2: the config's globs classified the files before the budget ran out, so
/// the source stays `rules`. Only `config.error` says what happened.
#[test]
fn a_spent_budget_leaves_the_source_at_rules() {
    let s = governance_and_config_change();
    let m = build_with(&s, &work(1));
    assert_eq!(m.config.error.as_deref(), Some(GLOB_WORK_EXCEEDED));
    assert_eq!(m.config.source, "rules");
    assert!(m.config.oid.is_some());
    assert_eq!(m.config.reason, None);
}

/// An earlier error is kept: the first one wins (R44).
#[test]
fn a_spent_budget_keeps_an_earlier_config_error() {
    let m = build_with(&bad_config("unknown_key"), &work(1));
    assert_eq!(m.config.error.as_deref(), Some("unknown_key"));
    assert!(m.hunks.iter().all(|h| h.tier == Tier::T0), "{:?}", m.hunks);
    assert!(m.hunks.iter().all(|h| h.flags.contains(&Flag::ConfigError)));
}

#[test]
fn the_same_model_is_built_twice() {
    let s = governance_and_config_change();
    let [a, l, _] = units();
    for budget in [u64::MAX, a + l - 1, 1] {
        assert_eq!(build_with(&s, &work(budget)), build_with(&s, &work(budget)));
    }
}

#[test]
fn a_glob_work_of_zero_is_a_usage_error() {
    let s = governance_and_config_change();
    match build_model(s.repo.path(), &s.base, &s.head, None, &work(0)) {
        Err(Error::Usage(m)) => assert!(m.contains("max_glob_work"), "{m}"),
        other => panic!("expected a usage error, got {other:?}"),
    }
}

/// An honest change stays under the default: 250,000 files with 60-byte paths
/// against the built-ins and a config of 100 globs of two wildcards each.
#[test]
fn an_honest_change_stays_under_the_default_budget() {
    let globs: Vec<String> = (0..100).map(|i| format!("'pkg{i}/**'")).collect();
    let config = format!("version = 1\n[tiers]\nt1 = [{}]\n", globs.join(","));
    let rules = RuleSet::parse(config.as_bytes()).expect("parses");
    let per_path = rules.work_units(60);
    // The 100 config globs alone cost 3 units each for each of the 61 bytes
    // plus one, so the charge is not zero.
    assert!(per_path >= 100 * 3 * 61, "per path {per_path}");
    let total = per_path.saturating_mul(250_000);
    let budget = Options::default().max_glob_work;
    // Less than 70 percent of the budget: an honest change is not close to it.
    assert!(
        total < budget / 10 * 7,
        "{total} units of {budget} (per path {per_path})"
    );
}

// ---- content kind (R45 to R47, ADR 0021) ----

/// The content kind of a file: every hunk of a file carries the same.
fn kind_of(m: &Model, path: &str) -> ContentKind {
    let hunks = hunks_of(m, path);
    for h in &hunks {
        assert_eq!(h.content_kind, hunks[0].content_kind, "{path}");
    }
    hunks[0].content_kind
}

/// One file for each path, edited at `head`, with the config at `base`.
fn edited(config: &[u8], paths: &[&str]) -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG, config);
    for p in paths {
        repo.write(p, b"one\ntwo\n");
    }
    let base = repo.commit("base");
    for p in paths {
        repo.write(p, b"one\ntwo\nthree\n");
    }
    let head = repo.commit("edit");
    Scenario { repo, base, head }
}

#[test]
fn content_kind_follows_the_path_in_the_model() {
    let table = [
        ("docs/adr/0001-x.md", ContentKind::Governance),
        ("AGENTS.md", ContentKind::Governance),
        ("tests/t.rs", ContentKind::Test),
        ("conftest.py", ContentKind::Test),
        ("Cargo.toml", ContentKind::Config),
        ("gen/out.json", ContentKind::Generated),
        ("Cargo.lock", ContentKind::Lockfile),
        ("README.md", ContentKind::Prose),
        ("src/lib.rs", ContentKind::Code),
    ];
    let paths: Vec<&str> = table.iter().map(|(p, _)| *p).collect();
    let m = build(&edited(b"version = 1\ngenerated = ['gen/**']\n", &paths));
    for (path, want) in table {
        assert_eq!(kind_of(&m, path), want, "{path}");
    }
    // The kind is a label: it moves no tier. `conftest.py` is a test at t0 (R47).
    assert_eq!(class_of(&m, "conftest.py").0, Tier::T0);
    assert_eq!(class_of(&m, "Cargo.lock").0, Tier::T3);
    assert_eq!(class_of(&m, "gen/out.json").0, Tier::T2);
}

/// A head file whose name a case-insensitive checkout reads as a governance
/// file is `governance` in the model, as its tier is `t0` (F1 of M1.1).
#[test]
fn a_head_added_governance_spelling_is_governance_in_the_model() {
    let mut repo = RepoBuilder::new();
    repo.write("README.md", b"x\n");
    let base = repo.commit("base");
    repo.write("sub/agents.md", b"new rules\n");
    repo.write("docs/ADR/0009.md", b"new decision\n");
    let head = repo.commit("add governance under other spellings");
    let m = build(&Scenario { repo, base, head });
    for path in ["sub/agents.md", "docs/ADR/0009.md"] {
        assert_eq!(class_of(&m, path).0, Tier::T0, "{path}");
        assert_eq!(kind_of(&m, path), ContentKind::Governance, "{path}");
    }
}

/// The new path names the content kind of a rename, the old one only for a
/// deleted file, and every hunk of a file has the same kind.
#[test]
fn content_kind_is_per_hunk_and_follows_the_new_path_of_a_rename() {
    let mut repo = RepoBuilder::new();
    let text = |n: usize| -> Vec<u8> {
        (0..n)
            .map(|i| format!("line {i}\n"))
            .collect::<String>()
            .into_bytes()
    };
    repo.write("src/old_name.rs", &text(20));
    repo.write("tests/gone_test.py", &text(5));
    let base = repo.commit("base");
    repo.remove("src/old_name.rs");
    repo.write("docs/adr/0003-new.md", &text(20));
    repo.remove("tests/gone_test.py");
    let head = repo.commit("rename into governance, delete a test");
    let m = build(&Scenario { repo, base, head });
    let renamed = m
        .files
        .iter()
        .find(|f| f.new_path.as_deref() == Some("docs/adr/0003-new.md"));
    assert_eq!(
        renamed.map(|f| f.status.as_str()),
        Some("renamed"),
        "{:?}",
        m.files
    );
    assert_eq!(kind_of(&m, "docs/adr/0003-new.md"), ContentKind::Governance);
    // Deleted: the old path decides.
    assert_eq!(kind_of(&m, "tests/gone_test.py"), ContentKind::Test);
    // A file with several hunks has one kind on all of them.
    let mut repo = RepoBuilder::new();
    let many = |edit: bool| -> Vec<u8> {
        (0..60)
            .map(|i| {
                if edit && i % 20 == 5 {
                    format!("EDITED {i}\n")
                } else {
                    format!("line {i}\n")
                }
            })
            .collect::<String>()
            .into_bytes()
    };
    repo.write("tests/many.rs", &many(false));
    let base = repo.commit("base");
    repo.write("tests/many.rs", &many(true));
    let head = repo.commit("edit three places");
    let m = build(&Scenario { repo, base, head });
    let hunks = hunks_of(&m, "tests/many.rs");
    assert!(hunks.len() >= 3, "{}", hunks.len());
    assert!(hunks.iter().all(|h| h.content_kind == ContentKind::Test));
}

/// The generated globs are charged to the meter, like the tier globs (R44): a
/// glob with a wildcard costs `(wildcards + 1) * (path_len + 1)` for the path
/// that names the content kind.
#[test]
fn a_generated_glob_is_charged_to_the_meter() {
    let with = RuleSet::parse(b"version = 1\ngenerated = ['z*.json']\n").expect("parses");
    let without = RuleSet::parse(b"version = 1\n").expect("parses");
    let len = "zgen.json".len();
    assert_eq!(with.generated_units(len), 2 * (len as u64 + 1));
    assert_eq!(without.generated_units(len), 0);
    // Three files in path order. The budget covers the tier globs of all three
    // and the generated globs of the first two, and is one unit short for the
    // last: it trips there, on the generated charge.
    let s = edited(
        b"version = 1\ngenerated = ['z*.json']\n",
        &["AGENTS.md", "lib/a.rs", "zgen.json"],
    );
    let tier_units: u64 = ["AGENTS.md", "lib/a.rs", "zgen.json"]
        .iter()
        .map(|p| with.work_units(p.len()))
        .sum();
    let kind_units: u64 = ["AGENTS.md", "lib/a.rs", "zgen.json"]
        .iter()
        .map(|p| with.generated_units(p.len()))
        .sum();
    assert!(kind_units > 0);
    let m = build_with(&s, &work(tier_units + kind_units));
    assert_eq!(m.config.error, None);
    assert_eq!(kind_of(&m, "zgen.json"), ContentKind::Generated);
    let m = build_with(&s, &work(tier_units + kind_units - 1));
    assert_eq!(m.config.error.as_deref(), Some(GLOB_WORK_EXCEEDED));
    assert_eq!(
        class_of(&m, "zgen.json"),
        (Tier::T0, vec![Flag::ConfigError])
    );
}

/// When the meter is spent, the later files get their content kind from the
/// built-in rules only: no `generated` glob and no `[[governs]]` doc of the
/// config (R44, ADR 0021). Governance and the lockfile names still apply.
#[test]
fn a_spent_budget_gives_the_later_files_built_in_content_kinds() {
    let config = b"version = 1\ngenerated = ['gen/**', 'zgen.json']\n\
        [[governs]]\ndoc = 'zguide.md'\npaths = ['src/**']\n";
    let paths = [
        "AGENTS.md",
        "gen/a.json",
        "z/Cargo.lock",
        "zgen.json",
        "zguide.md",
        "zz/AGENTS.md",
    ];
    let s = edited(config, &paths);
    let honest = build(&s);
    assert_eq!(kind_of(&honest, "gen/a.json"), ContentKind::Generated);
    assert_eq!(kind_of(&honest, "zgen.json"), ContentKind::Generated);
    assert_eq!(kind_of(&honest, "zguide.md"), ContentKind::Governance);
    // A budget of the first file only: the second and every later file trip.
    let rules = RuleSet::parse(config).expect("parses");
    let first = rules.work_units("AGENTS.md".len()) + rules.generated_units("AGENTS.md".len());
    let m = build_with(&s, &work(first));
    assert_eq!(m.config.error.as_deref(), Some(GLOB_WORK_EXCEEDED));
    assert_eq!(kind_of(&m, "AGENTS.md"), ContentKind::Governance);
    // The config's rules are gone; the built-ins stay.
    assert_eq!(kind_of(&m, "gen/a.json"), ContentKind::Config);
    assert_eq!(kind_of(&m, "zgen.json"), ContentKind::Config);
    assert_eq!(kind_of(&m, "zguide.md"), ContentKind::Prose);
    assert_eq!(kind_of(&m, "z/Cargo.lock"), ContentKind::Lockfile);
    assert_eq!(kind_of(&m, "zz/AGENTS.md"), ContentKind::Governance);
    // Every later file is t0 with the flag, whatever its kind.
    assert!(m.hunks.iter().all(|h| h.flags.contains(&Flag::ConfigError)));
}

// ---- change kind (ADR 0011) ----

fn change_kinds(m: &Model, path: &str) -> Vec<ChangeKind> {
    hunks_of(m, path).iter().map(|h| h.change_kind).collect()
}

fn is_zero_line(h: &ModelHunk) -> bool {
    (h.old_start, h.old_len, h.new_start, h.new_len) == (0, 0, 0, 0)
}

/// A hunk with no lines of a file that is a 100 percent rename with an
/// unchanged mode is `renamed`. The file may be text, binary, an LFS pointer or
/// text that is not UTF-8: the ids are the same on both sides.
#[test]
fn exact_rename_is_renamed() {
    let s = review_testkit::rename_pure();
    let m = build(&s);
    assert_eq!(m.files[0].status, "renamed");
    assert_eq!(m.files[0].similarity_percent, Some(100));
    let hunks = hunks_of(&m, "renamed_a.txt");
    assert_eq!(hunks.len(), 1);
    assert!(is_zero_line(hunks[0]));
    assert_eq!(hunks[0].change_kind, ChangeKind::Renamed);
    // Other content classes of an exact rename.
    let m = build(&review_testkit::eq_classes());
    for path in [
        "bin_new.dat",
        "ptr_new.dat",
        "latin_new.txt",
        "text_new.txt",
        "big_new.txt",
    ] {
        let file = m
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .unwrap_or_else(|| panic!("{path}"));
        assert_eq!(file.status, "renamed", "{path}");
        assert_eq!(change_kinds(&m, path), [ChangeKind::Renamed], "{path}");
    }
    // A mode change alone, with no rename, is an edit.
    assert_eq!(change_kinds(&m, "mode_txt.sh"), [ChangeKind::Edit]);
    assert_eq!(change_kinds(&m, "mode_bin.dat"), [ChangeKind::Edit]);
}

/// A rename that also changes the mode is not collapsible (ADR 0011), so its
/// hunk is an edit.
#[test]
fn rename_with_mode_change_is_edit() {
    let mut repo = RepoBuilder::new();
    let text: String = (0..12).map(|i| format!("script line {i}\n")).collect();
    repo.write("tools/old.sh", text.as_bytes());
    let base = repo.commit("base");
    repo.remove("tools/old.sh");
    repo.write("tools/new.sh", text.as_bytes());
    repo.chmod_x("tools/new.sh");
    let head = repo.commit("rename and chmod");
    let m = build(&Scenario { repo, base, head });
    let file = &m.files[0];
    assert_eq!(file.status, "renamed", "{file:?}");
    assert_ne!(file.old_mode, file.new_mode);
    let hunks = hunks_of(&m, "tools/new.sh");
    assert!(is_zero_line(hunks[0]));
    assert_eq!(change_kinds(&m, "tools/new.sh"), [ChangeKind::Edit]);
}

/// A rename with edits keeps its line hunks, and they are edits.
#[test]
fn fuzzy_rename_keeps_line_hunks_as_edit() {
    let m = build(&review_testkit::rename_edit());
    assert_eq!(m.files[0].status, "renamed");
    assert!(m.files[0].similarity_percent.is_some_and(|p| p < 100));
    let kinds = change_kinds(&m, "b2.txt");
    assert!(!kinds.is_empty());
    assert!(hunks_of(&m, "b2.txt").iter().all(|h| !is_zero_line(h)));
    assert!(kinds.iter().all(|k| *k == ChangeKind::Edit), "{kinds:?}");
}

/// A fuzzy rename whose zero-line hunk comes from the kind of the file (a binary
/// one: its blobs differ, so nothing is collapsible) is an edit.
#[test]
fn a_fuzzy_rename_with_no_line_hunks_is_edit() {
    let mut repo = RepoBuilder::new();
    let blob = |tweak: bool| -> Vec<u8> {
        let mut b = vec![0u8];
        for i in 0..4000u32 {
            b.push((i % 251) as u8 + 1);
        }
        if tweak {
            for i in (0..4000).step_by(400) {
                b[i + 1] = 255;
            }
        }
        b
    };
    repo.write("assets/old.bin", &blob(false));
    let base = repo.commit("base");
    repo.remove("assets/old.bin");
    repo.write("assets/new.bin", &blob(true));
    let head = repo.commit("rename and tweak a binary");
    let m = build(&Scenario { repo, base, head });
    let file = &m.files[0];
    assert_eq!(file.status, "renamed", "{file:?}");
    assert!(file.similarity_percent.is_some_and(|p| p < 100), "{file:?}");
    let hunks = hunks_of(&m, "assets/new.bin");
    assert!(is_zero_line(hunks[0]), "a binary file has no line hunks");
    assert_eq!(change_kinds(&m, "assets/new.bin"), [ChangeKind::Edit]);
}

/// ADR 0011: a top-tier or flagged hunk never collapses. M1 has no collapse
/// field, so `renamed` is a label: the hunk of a rename into `.claude/` is in the
/// model, at `t0`, with the kind `renamed`.
#[test]
fn renamed_t0_hunk_is_still_listed() {
    let m = build(&rename("src/x.rs", ".claude/x.rs"));
    let hunks = hunks_of(&m, ".claude/x.rs");
    assert_eq!(hunks.len(), 1);
    assert_eq!(hunks[0].tier, Tier::T0);
    assert_eq!(hunks[0].change_kind, ChangeKind::Renamed);
    // And a rename into the rules directory, which is also flagged.
    let m = build(&rename("elsewhere/new.toml", ".review-tool/new.toml"));
    let hunks = hunks_of(&m, ".review-tool/new.toml");
    assert_eq!(hunks[0].change_kind, ChangeKind::Renamed);
    assert_eq!(hunks[0].flags, [Flag::RulesChanged]);
    assert_eq!(hunks[0].tier, Tier::T0);
}
