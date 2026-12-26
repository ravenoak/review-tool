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
    // The `paths` globs of the `[[governs]]` entry are charged for the file too (R72).
    let len = "AGENTS.md".len();
    let first = rules.work_units(len) + rules.generated_units(len) + rules.governs_units(len);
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

// ---- character and marker flags (ADR 0021, R48 to R50) ----

fn flags_of(m: &Model, path: &str) -> Vec<Flag> {
    class_of(m, path).1
}

/// Added lines with U+202E, U+200B, ESC or a stray CR are flagged, and the
/// flag moves no tier and no content kind (P4): the lockfile stays a lockfile
/// at `t3`.
#[test]
fn bidi_in_an_added_line_is_flagged() {
    let m = build(&review_testkit::bidi_added_line());
    assert_eq!(flags_of(&m, "Cargo.lock"), [Flag::Bidi]);
    assert_eq!(kind_of(&m, "Cargo.lock"), ContentKind::Lockfile);
    assert_eq!(class_of(&m, "Cargo.lock").0, Tier::T3);
}

#[test]
fn zero_width_and_control_are_flagged() {
    let m = build(&review_testkit::bidi_added_line());
    assert_eq!(flags_of(&m, "docs/notes.md"), [Flag::ZeroWidth]);
    assert_eq!(flags_of(&m, "src/ctl.py"), [Flag::Control]);
    assert_eq!(flags_of(&m, "src/midcr.txt"), [Flag::Control]);
}

/// Only the new side is scanned (R48): a hunk that removes a line with U+202E
/// is not flagged, and a CRLF ending, a tab and an accent are not characters
/// to flag. The hunks are still listed.
#[test]
fn a_removed_line_with_bidi_is_not_flagged() {
    let m = build(&review_testkit::bidi_added_line());
    assert_eq!(flags_of(&m, "src/removed.rs"), []);
    let removed = hunks_of(&m, "src/removed.rs");
    assert!(removed.iter().all(|h| h.new_len == 0 && h.old_len > 0));
    assert_eq!(flags_of(&m, "src/crlf.txt"), []);
    assert_eq!(flags_of(&m, "src/clean.rs"), []);
}

/// A hunk with no lines has no characters to scan.
#[test]
fn a_hunk_with_no_lines_has_no_character_flags() {
    // A pure rename of a file whose text holds U+202E.
    let mut repo = RepoBuilder::new();
    let text = "line one\nbidi \u{202e} here\nline three\n".repeat(3);
    repo.write("old/a.txt", text.as_bytes());
    let base = repo.commit("base");
    repo.remove("old/a.txt");
    repo.write("new/a.txt", text.as_bytes());
    let head = repo.commit("rename");
    let m = build(&Scenario { repo, base, head });
    let hunks = hunks_of(&m, "new/a.txt");
    assert!(is_zero_line(hunks[0]));
    assert_eq!(flags_of(&m, "new/a.txt"), []);
}

/// A head `@generated` line is a claim and nothing more (R49, ADR 0011): on a
/// governance file the tier, the content kind and the hunk stay, and the flag
/// is added.
#[test]
fn at_generated_in_head_adds_claims_generated_only() {
    let m = build(&review_testkit::generated_markers());
    assert_eq!(flags_of(&m, "gen/marked.rs"), [Flag::ClaimsGenerated]);
    assert_eq!(kind_of(&m, "gen/marked.rs"), ContentKind::Code);
    let adr = "docs/adr/0001-x.md";
    assert_eq!(class_of(&m, adr), (Tier::T0, vec![Flag::ClaimsGenerated]));
    assert_eq!(kind_of(&m, adr), ContentKind::Governance);
    assert_eq!(change_kinds(&m, adr), [ChangeKind::Edit]);
    // No hunk is generated by a claim: no config said so.
    assert!(
        m.hunks
            .iter()
            .all(|h| h.content_kind != ContentKind::Generated)
    );
}

/// The marker counts on an added line within the first 40 lines of the new
/// file, and only on an added line.
#[test]
fn at_generated_counts_in_the_first_forty_lines_and_only_when_added() {
    let m = build(&review_testkit::generated_markers());
    assert_eq!(flags_of(&m, "lib/edge40.rs"), [Flag::ClaimsGenerated]);
    assert_eq!(flags_of(&m, "lib/edge41.rs"), []);
    assert_eq!(flags_of(&m, "lib/late.rs"), []);
    assert_eq!(flags_of(&m, "lib/old_marker.rs"), []);
}

#[test]
fn linguist_generated_in_head_attributes_flags() {
    let m = build(&review_testkit::generated_markers());
    for path in ["api.pb.rs", "vendor/x.rs", "keep/a.rs"] {
        assert_eq!(flags_of(&m, path), [Flag::ClaimsGenerated], "{path}");
        assert_eq!(kind_of(&m, path), ContentKind::Code, "{path}");
        assert_eq!(class_of(&m, path).0, Tier::T2, "{path}");
    }
}

#[test]
fn negated_linguist_generated_does_not_flag() {
    let m = build(&review_testkit::generated_markers());
    // A later line unsets the claim, and `=false` is no claim.
    assert_eq!(flags_of(&m, "keep/handwritten.rs"), []);
    assert_eq!(flags_of(&m, "docs/guide.md"), []);
    // The attributes file is a build file of the top tier, and holds no claim.
    assert_eq!(class_of(&m, ".gitattributes"), (Tier::T0, vec![]));
}

/// I4: the claims are data read from head. The rules commit's `.gitattributes`
/// does not matter, and neither does one that only the base has.
#[test]
fn gitattributes_is_read_from_head_and_not_from_the_rules_commit() {
    let mut repo = RepoBuilder::new();
    repo.write(".gitattributes", b"*.gen linguist-generated\n");
    repo.write("a.gen", b"one\n");
    repo.write("b.out", b"one\n");
    let base = repo.commit("base");
    // Head swaps the claim from `*.gen` to `*.out`.
    repo.write(".gitattributes", b"*.out linguist-generated\n");
    repo.write("a.gen", b"one\ntwo\n");
    repo.write("b.out", b"one\ntwo\n");
    let head = repo.commit("swap the claim");
    let s = Scenario { repo, base, head };
    let m = build(&s);
    assert_eq!(flags_of(&m, "a.gen"), []);
    assert_eq!(flags_of(&m, "b.out"), [Flag::ClaimsGenerated]);
    // Reading the rules from the head commit changes nothing about the claims.
    let rules = Some(s.head.as_str());
    let m2 = build_model(s.repo.path(), &s.base, &s.head, rules, &Options::default()).unwrap();
    assert_eq!(flags_of(&m2, "a.gen"), []);
    assert_eq!(flags_of(&m2, "b.out"), [Flag::ClaimsGenerated]);
}

#[test]
fn lockfile_new_registry_is_flagged() {
    let m = build(&review_testkit::lockfile_new_source());
    for path in [
        "new_registry/Cargo.lock",
        "new_git/Cargo.lock",
        "added/Cargo.lock",
    ] {
        assert_eq!(flags_of(&m, path), [Flag::LockfileNewSource], "{path}");
        // The flag changes neither the kind nor the tier.
        assert_eq!(kind_of(&m, path), ContentKind::Lockfile, "{path}");
        assert_eq!(class_of(&m, path).0, Tier::T3, "{path}");
        // Every hunk of the file has it.
        assert!(
            hunks_of(&m, path)
                .iter()
                .all(|h| h.flags == [Flag::LockfileNewSource])
        );
    }
}

#[test]
fn lockfile_same_sources_is_not_flagged() {
    let m = build(&review_testkit::lockfile_new_source());
    for path in ["same_sources/Cargo.lock", "path_package/Cargo.lock"] {
        assert_eq!(flags_of(&m, path), [], "{path}");
        assert_eq!(kind_of(&m, path), ContentKind::Lockfile, "{path}");
    }
}

/// A lockfile whose new side does not parse is flagged: the tool cannot prove
/// there is no new source, and a head must not be able to hide one by making
/// the file unparsable (R50 as ruled). The kind and the tier stay, and the
/// model is built. This replaces the plan's `lockfile_parse_error_flags_nothing`
/// by ruling.
#[test]
fn lockfile_new_side_unparsable_is_flagged() {
    let m = build(&review_testkit::lockfile_new_source());
    assert_eq!(flags_of(&m, "broken/Cargo.lock"), [Flag::LockfileNewSource]);
    assert_eq!(kind_of(&m, "broken/Cargo.lock"), ContentKind::Lockfile);
    assert_eq!(class_of(&m, "broken/Cargo.lock").0, Tier::T3);
    assert!(!hunks_of(&m, "broken/Cargo.lock").is_empty());
}

/// An unparsable old side makes every source of the new side new.
#[test]
fn lockfile_old_side_unparsable_is_flagged() {
    let m = build(&review_testkit::lockfile_new_source());
    assert_eq!(
        flags_of(&m, "old_broken/Cargo.lock"),
        [Flag::LockfileNewSource]
    );
    // But a new side with no source at all has nothing new.
    assert_eq!(flags_of(&m, "old_broken_no_source/Cargo.lock"), []);
    assert_eq!(
        kind_of(&m, "old_broken_no_source/Cargo.lock"),
        ContentKind::Lockfile
    );
}

#[test]
fn lockfile_both_unparsable_is_flagged() {
    let m = build(&review_testkit::lockfile_new_source());
    assert_eq!(
        flags_of(&m, "both_broken/Cargo.lock"),
        [Flag::LockfileNewSource]
    );
}

/// A removed lockfile has no new side, so there is nothing to flag.
#[test]
fn a_deleted_lockfile_does_not_flag() {
    let m = build(&review_testkit::lockfile_new_source());
    assert_eq!(flags_of(&m, "deleted/Cargo.lock"), []);
    assert_eq!(kind_of(&m, "deleted/Cargo.lock"), ContentKind::Lockfile);
}

/// This pins a gap, not a wish: only `Cargo.lock` is parsed in M1.2, so a new
/// source in another lockfile format (here `yarn.lock`) is labeled `lockfile` at
/// `t3` and its sources are not inspected. Issue #66 tracks it; when another
/// format is read, this test changes with that work.
#[test]
fn other_lockfile_formats_are_not_inspected_yet() {
    let m = build(&review_testkit::lockfile_new_source());
    assert_eq!(flags_of(&m, "other_names/yarn.lock"), []);
    assert_eq!(kind_of(&m, "other_names/yarn.lock"), ContentKind::Lockfile);
    assert_eq!(class_of(&m, "other_names/yarn.lock").0, Tier::T3);
}

// ---- resource bounds of the flags ----

/// An attributes file over `max_blob_bytes` is not read: no claim, no failure.
#[test]
fn a_gitattributes_over_the_cap_is_ignored() {
    let s = review_testkit::generated_markers();
    let cap = review_testkit::MARKER_ATTRIBUTES.len() as u64 - 1;
    let opts = Options {
        max_blob_bytes: cap,
        ..Options::default()
    };
    let m = build_with(&s, &opts);
    for path in ["api.pb.rs", "vendor/x.rs", "keep/a.rs"] {
        assert_eq!(flags_of(&m, path), [], "{path}");
    }
    // And one byte more of room reads it.
    let opts = Options {
        max_blob_bytes: cap + 1,
        ..Options::default()
    };
    let m = build_with(&s, &opts);
    assert_eq!(flags_of(&m, "api.pb.rs"), [Flag::ClaimsGenerated]);
}

/// At most 2,000 lines of the attributes are used.
#[test]
fn a_gitattributes_uses_at_most_2000_lines() {
    let attrs = |claim_at: usize| -> Vec<u8> {
        let mut text = "# filler\n".repeat(claim_at - 1);
        text.push_str("*.gen linguist-generated\n");
        text.into_bytes()
    };
    for (claim_at, flagged) in [(2000, true), (2001, false)] {
        let mut repo = RepoBuilder::new();
        repo.write("a.gen", b"one\n");
        let base = repo.commit("base");
        repo.write(".gitattributes", &attrs(claim_at));
        repo.write("a.gen", b"one\ntwo\n");
        let head = repo.commit("claim");
        let m = build(&Scenario { repo, base, head });
        let want: Vec<Flag> = if flagged {
            vec![Flag::ClaimsGenerated]
        } else {
            Vec::new()
        };
        assert_eq!(flags_of(&m, "a.gen"), want, "claim on line {claim_at}");
    }
}

/// A glob over 256 bytes or with more than 8 wildcards in the attributes is
/// ignored, as in a config, but the rest of the file is read (R49).
#[test]
fn a_long_or_wild_attributes_glob_is_ignored() {
    let long = format!("{}.gen linguist-generated\n", "d/".repeat(130));
    let wild = "a*b*c*d*e*f*g*h*i*j.wild linguist-generated\n";
    let ok = "*.ok linguist-generated\n";
    let mut repo = RepoBuilder::new();
    repo.write("x.ok", b"one\n");
    repo.write("a1b2c3d4e5f6g7h8i9j.wild", b"one\n");
    let base = repo.commit("base");
    repo.write(".gitattributes", format!("{long}{wild}{ok}").as_bytes());
    repo.write("x.ok", b"one\ntwo\n");
    repo.write("a1b2c3d4e5f6g7h8i9j.wild", b"one\ntwo\n");
    let head = repo.commit("claims");
    let m = build(&Scenario { repo, base, head });
    assert_eq!(flags_of(&m, "x.ok"), [Flag::ClaimsGenerated]);
    assert_eq!(flags_of(&m, "a1b2c3d4e5f6g7h8i9j.wild"), []);
}

/// The attribute globs are charged to the glob work meter like the others
/// (R44): `*.pb.rs` costs two units and `vendor/**` three, for each byte of the
/// path that names a file, plus one. A budget one unit short spends the meter on
/// that file.
#[test]
fn attribute_globs_are_charged_to_the_meter() {
    let s = review_testkit::generated_markers();
    let rules = RuleSet::builtin();
    // Files in path order; the one that names each kind is the new path, and
    // every file has the new path. `.gitattributes` is `t0` and is charged too.
    let m = build(&s);
    let paths: Vec<String> = m
        .files
        .iter()
        .map(|f| f.new_path.clone().expect("a path"))
        .collect();
    // The attributes: `*.pb.rs` 2, `vendor/**` 3, `keep/**` 3, `keep/handwritten.rs`
    // 1, `docs/**` 3.
    let per_byte_plus_one = 2 + 3 + 3 + 1 + 3;
    let total: u64 = paths
        .iter()
        .map(|p| rules.work_units(p.len()) + per_byte_plus_one * (p.len() as u64 + 1))
        .sum();
    let m = build_with(&s, &work(total));
    assert_eq!(m.config.error, None, "the exact budget passes");
    let m = build_with(&s, &work(total - 1));
    assert_eq!(m.config.error.as_deref(), Some(GLOB_WORK_EXCEEDED));
    // The claim is not read for a file after the meter is spent.
    assert_eq!(
        class_of(&m, "vendor/x.rs"),
        (Tier::T0, vec![Flag::ConfigError])
    );
}

/// A file the diff budget spent has no line hunks, so nothing is scanned and no
/// flag is made: the file stays listed (I6, P4).
#[test]
fn a_file_with_no_line_hunks_is_not_scanned() {
    let s = review_testkit::bidi_added_line();
    let opts = Options {
        max_total_diff_bytes: 1,
        ..Options::default()
    };
    let m = build_with(&s, &opts);
    assert!(!m.hunks.is_empty());
    assert!(m.hunks.iter().all(is_zero_line), "nothing is diffed");
    // No flag comes from a line, because no line was read. The one flag left is
    // the lockfile's: a `Cargo.lock` that was not compared and has a new side is
    // flagged (R50, F1 of the M1.2 review), where this test used to expect none.
    for h in &m.hunks {
        assert!(
            h.flags
                .iter()
                .all(|f| matches!(f, Flag::RulesChanged | Flag::LockfileNewSource)),
            "{h:?}"
        );
    }
    assert_eq!(flags_of(&m, "Cargo.lock"), [Flag::LockfileNewSource]);
    assert_eq!(flags_of(&m, "docs/notes.md"), []);
    // The same under the blob cap: a file over it is not read.
    let opts = Options {
        max_blob_bytes: 5,
        ..Options::default()
    };
    let m = build_with(&s, &opts);
    assert!(m.hunks.iter().all(|h| !h.flags.contains(&Flag::Bidi)));
}

/// A `Cargo.lock` over `max_blob_bytes` is not read, so not parsed. The tool
/// cannot prove there is no new source, so it is flagged (R50, F1 of the M1.2
/// review: this test used to expect no flag). The model is built.
#[test]
fn a_cargo_lock_over_the_cap_is_not_parsed() {
    let s = review_testkit::lockfile_new_source();
    let base_len = m_len(&s, "new_registry/Cargo.lock");
    let opts = Options {
        max_blob_bytes: base_len,
        ..Options::default()
    };
    let m = build_with(&s, &opts);
    // The head file is longer than the base's: over the cap, not read.
    assert_eq!(
        flags_of(&m, "new_registry/Cargo.lock"),
        [Flag::LockfileNewSource]
    );
    assert!(
        m.not_analyzed
            .iter()
            .any(|n| n.path == "new_registry/Cargo.lock"
                && n.reason == review_core::model::Reason::TooLarge),
        "{:?}",
        m.not_analyzed
    );
    assert_eq!(
        kind_of(&m, "new_registry/Cargo.lock"),
        ContentKind::Lockfile
    );
}

/// The size of the new blob at `path` at head, from the file list's new oid.
fn m_len(s: &Scenario, path: &str) -> u64 {
    let m = build(s);
    let file = m
        .files
        .iter()
        .find(|f| f.new_path.as_deref() == Some(path))
        .expect("file");
    let oid = file.old_oid.clone().expect("old oid");
    let repo = review_core::Repo::open(s.repo.path()).expect("open");
    let id = gix::ObjectId::from_hex(oid.as_bytes()).expect("oid");
    repo.blob_size(id).expect("size")
}

/// Hostile text in a `Cargo.lock`: nesting a hundred thousand deep, within the
/// size cap, fails to parse. That is flagged (the tool cannot prove there is no
/// new source) and the model is built.
#[test]
fn a_deeply_nested_cargo_lock_is_flagged_and_does_not_fail() {
    let mut repo = RepoBuilder::new();
    repo.write("Cargo.lock", b"version = 3\n");
    let base = repo.commit("base");
    let deep = format!("a = {}\n", "[".repeat(300_000));
    repo.write("Cargo.lock", deep.as_bytes());
    let head = repo.commit("hostile lockfile");
    let m = build(&Scenario { repo, base, head });
    assert_eq!(flags_of(&m, "Cargo.lock"), [Flag::LockfileNewSource]);
    assert_eq!(kind_of(&m, "Cargo.lock"), ContentKind::Lockfile);
}

// ---- fixtures for M1.4 (Task 10) ----

/// Each new fixture is in both registries, so the loops that open every
/// scenario, run `check` and compare with the I1 oracle cover it.
#[test]
fn the_m1_4_fixtures_are_in_the_registries() {
    for name in [
        "whitespace_changes",
        "lockfile_and_generated",
        "mechanical_group_with_deviant",
    ] {
        assert!(
            openable_scenarios().iter().any(|(n, _)| *n == name),
            "{name} is not openable"
        );
        assert!(
            review_testkit::git_safe_scenarios()
                .iter()
                .any(|(n, _)| *n == name),
            "{name} is not git safe"
        );
    }
}

/// `moved_items` is in both registries, so the loops over every scenario cover it.
#[test]
fn the_moved_items_fixture_is_in_the_registries() {
    let name = "moved_items";
    assert!(
        openable_scenarios().iter().any(|(n, _)| *n == name),
        "{name} is not openable"
    );
    assert!(
        review_testkit::git_safe_scenarios()
            .iter()
            .any(|(n, _)| *n == name),
        "{name} is not git safe"
    );
}

/// `check` passes on each, with the files the fixture says it changes.
#[test]
fn the_m1_4_fixtures_model_and_pass_check() {
    for (name, s, files) in [
        (
            "whitespace_changes",
            review_testkit::whitespace_changes(),
            6,
        ),
        (
            "lockfile_and_generated",
            review_testkit::lockfile_and_generated(),
            6,
        ),
        (
            "mechanical_group_with_deviant",
            review_testkit::mechanical_group_with_deviant(),
            15,
        ),
    ] {
        let m = build(&s);
        assert_eq!(m.files.len(), files, "{name}");
        assert_eq!(m.config.error, None, "{name}");
        review_core::check_conservation(s.repo.path(), &m, &review_core::Options::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

/// The kinds, tiers and flags that M1.4 will start from.
#[test]
fn lockfile_and_generated_has_the_kinds_and_flags_the_fixture_names() {
    let m = build(&review_testkit::lockfile_and_generated());
    let t = |path: &str| (class_of(&m, path).0, kind_of(&m, path), flags_of(&m, path));
    assert_eq!(
        t("Cargo.lock"),
        (
            Tier::T3,
            ContentKind::Lockfile,
            vec![Flag::LockfileNewSource]
        )
    );
    assert_eq!(
        t("package-lock.json"),
        (Tier::T3, ContentKind::Lockfile, vec![])
    );
    assert_eq!(
        t("gen/schema.rs"),
        (Tier::T2, ContentKind::Generated, vec![])
    );
    assert_eq!(
        t("src/proto.pb.rs"),
        (Tier::T2, ContentKind::Code, vec![Flag::ClaimsGenerated])
    );
    assert_eq!(t("src/lib.rs"), (Tier::T2, ContentKind::Code, vec![]));
}

// ---- a lockfile the tool cannot compare (F1, F2 of the M1.2 review; R50) ----

/// Options that keep `Cargo.lock` of `lockfile_unprovable` from being diffed, and
/// the reason each gives. The base is under the blob cap and the head is over it.
fn unprovable_options() -> Vec<(&'static str, Options, review_core::model::Reason)> {
    use review_core::model::Reason;
    vec![
        (
            "blob cap",
            Options {
                max_blob_bytes: review_testkit::LOCKFILE_UNPROVABLE_CAP,
                ..Options::default()
            },
            Reason::TooLarge,
        ),
        (
            "diff budget",
            Options {
                max_total_diff_bytes: 1,
                ..Options::default()
            },
            Reason::DiffBudgetExceeded,
        ),
        (
            "line bound",
            Options {
                max_total_diff_lines: 1,
                ..Options::default()
            },
            Reason::DiffWorkExceeded,
        ),
        (
            "hunk cap",
            Options {
                max_hunks: 1,
                ..Options::default()
            },
            Reason::HunkCapExceeded,
        ),
    ]
}

/// A head must not hide a new lockfile source by keeping the pair from being
/// compared: past the blob cap, the diff budget, the line bound or the hunk cap
/// the tool cannot prove there is no new source, so it flags (R50). The kind and
/// the tier stay.
#[test]
fn a_cargo_lock_the_tool_cannot_compare_is_flagged() {
    let s = review_testkit::lockfile_unprovable();
    // With no bound the pair is compared, has line hunks and is flagged for the
    // source it adds.
    let m = build(&s);
    assert_eq!(flags_of(&m, "Cargo.lock"), [Flag::LockfileNewSource]);
    assert!(hunks_of(&m, "Cargo.lock").len() >= 2, "two line hunks");
    for (what, opts, reason) in unprovable_options() {
        let m = build_with(&s, &opts);
        assert!(
            m.not_analyzed
                .iter()
                .any(|n| n.path == "Cargo.lock" && n.reason == reason),
            "{what}: {:?}",
            m.not_analyzed
        );
        assert_eq!(
            flags_of(&m, "Cargo.lock"),
            [Flag::LockfileNewSource],
            "{what}"
        );
        assert_eq!(kind_of(&m, "Cargo.lock"), ContentKind::Lockfile, "{what}");
        assert_eq!(class_of(&m, "Cargo.lock").0, Tier::T3, "{what}");
    }
}

/// The same at the default blob cap: a head Cargo.lock padded past 1 MiB.
#[test]
fn a_padded_cargo_lock_over_the_default_cap_is_flagged() {
    let mut repo = RepoBuilder::new();
    repo.write("big/Cargo.lock", b"version = 3\n");
    let base = repo.commit("base");
    let mut text = String::from(
        "version = 3\n\n[[package]]\nname = \"evil\"\nversion = \"0.1.0\"\nsource = \"registry+evil\"\n",
    );
    while text.len() < 1_100_000 {
        text.push_str("# padding padding padding padding padding padding padding\n");
    }
    repo.write("big/Cargo.lock", text.as_bytes());
    let head = repo.commit("pad");
    let m = build(&Scenario { repo, base, head });
    assert_eq!(flags_of(&m, "big/Cargo.lock"), [Flag::LockfileNewSource]);
    assert!(m.not_analyzed.iter().any(|n| n.path == "big/Cargo.lock"
        && n.reason == review_core::model::Reason::TooLarge));
}

/// Equal blobs (an exact rename, a mode change) have no new side to compare and
/// are not flagged, whatever the bounds. Another lockfile name is not flagged
/// either (#66).
#[test]
fn equal_blobs_and_other_names_are_not_flagged_when_the_pair_is_not_compared() {
    let s = review_testkit::lockfile_unprovable();
    let mut all = vec![("no bound", Options::default(), None)];
    all.extend(
        unprovable_options()
            .into_iter()
            .map(|(w, o, r)| (w, o, Some(r))),
    );
    for (what, opts, _) in all {
        let m = build_with(&s, &opts);
        assert_eq!(flags_of(&m, "modeonly/Cargo.lock"), [], "{what}");
        assert_eq!(flags_of(&m, "renamed/Cargo.lock"), [], "{what}");
        assert_eq!(flags_of(&m, "other/yarn.lock"), [], "{what}");
    }
}

/// The flag is for a file with a new side: a deleted `Cargo.lock` has none.
#[test]
fn a_deleted_cargo_lock_is_not_flagged_when_the_pair_is_not_compared() {
    let mut repo = RepoBuilder::new();
    repo.write("gone/Cargo.lock", b"version = 3\n");
    let base = repo.commit("base");
    repo.remove("gone/Cargo.lock");
    let head = repo.commit("delete");
    let m = build(&Scenario { repo, base, head });
    assert_eq!(flags_of(&m, "gone/Cargo.lock"), []);
}

/// F2: on a case-insensitive filesystem `cargo.lock` is the file Cargo reads, and
/// so are `CARGO.LOCK` and a name with a character that folds to ASCII
/// (U+212A is `k`). The FLAG follows the folded name. The kind and the tier stay
/// exact, as the built-in `t3` names are: `t2` is more attention than `t3`.
#[test]
fn a_case_folded_cargo_lock_name_is_flagged_but_keeps_its_exact_kind_and_tier() {
    for name in [
        "cargo.lock",
        "CARGO.LOCK",
        "Cargo.loc\u{212a}",
        "d/cargo.lock",
    ] {
        let mut repo = RepoBuilder::new();
        repo.write(name, b"version = 3\n");
        let base = repo.commit("base");
        repo.write(
            name,
            b"version = 3\n\n[[package]]\nname = \"p\"\nversion = \"1\"\nsource = \"registry+x\"\n",
        );
        let head = repo.commit("add a source");
        let m = build(&Scenario { repo, base, head });
        assert_eq!(flags_of(&m, name), [Flag::LockfileNewSource], "{name:?}");
        assert_eq!(kind_of(&m, name), ContentKind::Code, "{name:?}");
        assert_eq!(class_of(&m, name).0, Tier::T2, "{name:?}");
    }
    // A name that is not Cargo.lock in any spelling is not flagged.
    let mut repo = RepoBuilder::new();
    repo.write("cargo.lockx", b"version = 3\n");
    let base = repo.commit("base");
    repo.write(
        "cargo.lockx",
        b"version = 3\n\n[[package]]\nname = \"p\"\nversion = \"1\"\nsource = \"registry+x\"\n",
    );
    let head = repo.commit("add a source");
    let m = build(&Scenario { repo, base, head });
    assert_eq!(flags_of(&m, "cargo.lockx"), []);
}

// ---- a rename and governance, and a renamed symlink (F3, F4 of the M1.2 review) ----

fn twelve(tag: &str, edit: Option<usize>) -> Vec<u8> {
    (0..12)
        .map(|i| {
            if edit == Some(i) {
                format!("{tag} line {i} EDITED\n")
            } else {
                format!("{tag} line {i}\n")
            }
        })
        .collect::<String>()
        .into_bytes()
}

/// Moves of governance files out of governance, a move in, and ordinary moves.
fn governance_renames() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG, b"version = 1\ngenerated = ['gen/**']\n");
    repo.write("AGENTS.md", &twelve("agents", None));
    repo.write("CLAUDE.md", &twelve("claude", None));
    repo.write("CONSTITUTION.md", &twelve("constitution", None));
    repo.write("notes/in.md", &twelve("in", None));
    repo.write("src/a.json", &twelve("json", None));
    let base = repo.commit("base");
    repo.remove("AGENTS.md");
    repo.write("notes/old.md", &twelve("agents", None));
    repo.remove("CLAUDE.md");
    repo.write("notes/claude_old.md", &twelve("claude", Some(3)));
    repo.remove("CONSTITUTION.md");
    repo.write("gen/constitution.md", &twelve("constitution", None));
    repo.remove("notes/in.md");
    repo.write("docs/adr/0002-in.md", &twelve("in", None));
    repo.remove("src/a.json");
    repo.write("src/a.md", &twelve("json", None));
    let head = repo.commit("move files");
    Scenario { repo, base, head }
}

/// R51: a rename is `governance` if either path is. Moving `AGENTS.md` to
/// `notes/old.md` must not file the change under `prose` (the new path alone
/// would), whether the rename is exact, has edits, or lands in a `generated`
/// directory of the config. A move into governance is governance by its new
/// path. For every other kind the new path decides.
#[test]
fn a_rename_out_of_or_into_governance_is_governance() {
    let m = build(&governance_renames());
    // Out of governance: exact, with edits (line hunks), and into `generated`.
    for (path, exact) in [
        ("notes/old.md", true),
        ("notes/claude_old.md", false),
        ("gen/constitution.md", true),
    ] {
        let file = m
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .unwrap_or_else(|| panic!("{path}"));
        assert_eq!(file.status, "renamed", "{path}");
        assert_eq!(kind_of(&m, path), ContentKind::Governance, "{path}");
        assert_eq!(hunks_of(&m, path).iter().all(|h| is_zero_line(h)), exact);
    }
    // Into governance.
    assert_eq!(kind_of(&m, "docs/adr/0002-in.md"), ContentKind::Governance);
    // An ordinary move: the new path decides (json to prose).
    assert_eq!(kind_of(&m, "src/a.md"), ContentKind::Prose);
}

/// The old path of a rename is charged to the meter for the kind (R44, R51), like
/// the tier globs: a budget one unit short trips on the file.
#[test]
fn the_old_path_of_a_rename_is_charged_for_the_content_kind() {
    let config = b"version = 1\ngenerated = ['z*.json']\n";
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG, config);
    repo.write("old/a.md", &twelve("moved", None));
    let base = repo.commit("base");
    repo.remove("old/a.md");
    repo.write("zgen.json", &twelve("moved", None));
    let head = repo.commit("rename");
    let s = Scenario { repo, base, head };
    let rules = RuleSet::parse(config).expect("parses");
    let (old, new) = ("old/a.md".len(), "zgen.json".len());
    let tier = rules.work_units(old) + rules.work_units(new);
    let kind = rules.generated_units(old) + rules.generated_units(new);
    assert!(rules.generated_units(old) > 0);
    // The tier globs of `.review-tool/config.toml` are not charged (a rules path
    // is t0 and its globs are not evaluated), so the rename is the only charge.
    let m = build_with(&s, &work(tier + kind));
    assert_eq!(m.config.error, None);
    assert_eq!(kind_of(&m, "zgen.json"), ContentKind::Generated);
    let m = build_with(&s, &work(tier + kind - 1));
    assert_eq!(m.config.error.as_deref(), Some(GLOB_WORK_EXCEEDED));
}

/// F4, R52: an exact rename of a symlink is an `edit`. Its target is a relative
/// path and means something else after the move, so the move is not a proof that
/// nothing changed. The hunk is still listed and the symlink still `symlink` in
/// `not_analyzed`.
#[test]
fn an_exact_rename_of_a_symlink_is_edit() {
    let mut repo = RepoBuilder::new();
    repo.write("target.txt", b"one\n");
    repo.symlink("links/a", "../target.txt");
    let base = repo.commit("base");
    repo.remove("links/a");
    repo.symlink("deep/er/a", "../target.txt");
    let head = repo.commit("move the link");
    let m = build(&Scenario { repo, base, head });
    let file = m
        .files
        .iter()
        .find(|f| f.new_path.as_deref() == Some("deep/er/a"))
        .expect("the link");
    assert_eq!(file.status, "renamed", "the rename is found: {file:?}");
    assert_eq!(file.new_mode.as_deref(), Some("120000"));
    assert_eq!(change_kinds(&m, "deep/er/a"), [ChangeKind::Edit]);
    assert!(
        m.not_analyzed
            .iter()
            .any(|n| n.path == "deep/er/a" && n.reason == review_core::model::Reason::Symlink)
    );
}

// ---- the baseline of lockfile_new_source (R50, last ruling of the review) ----

/// The baseline for `lockfile_new_source` is the old blob only when the old and
/// the new path are both `Cargo.lock` names (the folded matcher of F2) in the
/// same directory, so only a case-only rename keeps it (R53). Otherwise it is
/// empty and any `source` in the new side flags: a file that held sources and
/// lands as a lockfile, in another directory or from another name, has every one
/// of them new to Cargo. An unparsable new side flags as before.
#[test]
fn the_baseline_is_the_old_blob_only_when_the_old_path_is_a_cargo_lock_name() {
    let m = build(&review_testkit::lockfile_baseline());
    let new = [Flag::LockfileNewSource];
    for (path, want) in [
        // A non-lockfile renamed exactly into the name: every source is new.
        ("exact_in/Cargo.lock", &new[..]),
        // The same lockfile moved to another directory: new where it lands (R53),
        // and a fixture that takes the real lockfile's place.
        ("b/Cargo.lock", &new[..]),
        ("Cargo.lock", &new[..]),
        // A lockfile moved out of the name, and a folded spelling in one
        // directory: nothing is new.
        ("vendor/out.dat", &[]),
        ("fold/CARGO.LOCK", &[]),
        // With edits: across directories the baseline is empty, and a case-only
        // rename keeps the old blob.
        ("y/Cargo.lock", &new[..]),
        ("case/Cargo.lock", &[]),
        // A source-less file into the name has nothing new, an unparsable one
        // cannot be proved so.
        ("plain/Cargo.lock", &[]),
        ("junk/Cargo.lock", &new[..]),
        // A rename with edits from another name: the baseline is empty too.
        ("edit/Cargo.lock", &new[..]),
        // The shared blob pair: the same two blobs, modified in place and moved
        // from another name. Only the second has the baseline of nothing.
        ("m/Cargo.lock", &[]),
        ("w/Cargo.lock", &new[..]),
    ] {
        assert_eq!(flags_of(&m, path), want, "{path}");
    }
    // The renames were found as renames.
    for path in [
        "exact_in/Cargo.lock",
        "edit/Cargo.lock",
        "w/Cargo.lock",
        "y/Cargo.lock",
        "case/Cargo.lock",
    ] {
        let file = m
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .unwrap_or_else(|| panic!("{path}"));
        assert_eq!(file.status, "renamed", "{path}");
    }
}

/// An exact rename into the name that the tool cannot read (over the blob cap)
/// cannot be proved to hold no source: flagged. The same file moved to another
/// directory with edits is flagged too (R53: its baseline is empty).
#[test]
fn an_unreadable_exact_rename_into_cargo_lock_is_flagged() {
    let body = {
        let mut text = String::from("version = 3\n");
        for i in 0..20 {
            text.push_str(&format!("# padding for the cap {i:03}\n"));
        }
        text.into_bytes()
    };
    let mut repo = RepoBuilder::new();
    repo.write("vendor/big.toml", &body);
    repo.write("a/Cargo.lock", &[body.as_slice(), b"# other\n"].concat());
    let base = repo.commit("base");
    repo.remove("vendor/big.toml");
    repo.write("exact/Cargo.lock", &body);
    repo.remove("a/Cargo.lock");
    repo.write("b/Cargo.lock", &[body.as_slice(), b"# other\n"].concat());
    let head = repo.commit("move");
    let s = Scenario { repo, base, head };
    let opts = Options {
        max_blob_bytes: 100,
        ..Options::default()
    };
    let m = build_with(&s, &opts);
    assert!(
        m.not_analyzed
            .iter()
            .any(|n| n.path == "exact/Cargo.lock"
                && n.reason == review_core::model::Reason::TooLarge)
    );
    assert_eq!(flags_of(&m, "exact/Cargo.lock"), [Flag::LockfileNewSource]);
    // `a/Cargo.lock` to `b/Cargo.lock` is a move across directories: the baseline
    // is empty (R53), so its source is new where it lands. (Before R53 the old
    // blob was the baseline and this was not flagged.)
    assert_eq!(flags_of(&m, "b/Cargo.lock"), [Flag::LockfileNewSource]);
}

/// A symlink whose target text is valid TOML with no source, renamed exactly into
/// the lockfile's name, is still unprovable: the tool never reads a symlink as
/// text (ADR 0008), so it flags.
#[test]
fn a_symlink_renamed_exactly_into_the_lockfile_name_is_flagged() {
    let mut repo = RepoBuilder::new();
    repo.symlink("v/link", "k=1");
    let base = repo.commit("base");
    repo.remove("v/link");
    repo.symlink("w/Cargo.lock", "k=1");
    let head = repo.commit("move");
    let m = build(&Scenario { repo, base, head });
    assert_eq!(flags_of(&m, "w/Cargo.lock"), [Flag::LockfileNewSource]);
}

// ---- tests that kill mutants found by the whole-pipeline review (F5) ----

/// ADR 0021: a deleted file has no head path, so no `.gitattributes` claim and no
/// charge for it. A claim that names the deleted path does not flag it.
#[test]
fn a_deleted_file_gets_no_attribute_claim() {
    let mut repo = RepoBuilder::new();
    repo.write("vendor/x.rs", b"one\ntwo\n");
    repo.write("vendor/y.rs", b"one\ntwo\n");
    let base = repo.commit("base");
    repo.remove("vendor/x.rs");
    repo.write("vendor/y.rs", b"one\ntwo\nthree\n");
    repo.write(".gitattributes", b"vendor/** linguist-generated\n");
    let head = repo.commit("delete one, claim the directory");
    let m = build(&Scenario { repo, base, head });
    assert_eq!(flags_of(&m, "vendor/y.rs"), [Flag::ClaimsGenerated]);
    assert_eq!(flags_of(&m, "vendor/x.rs"), []);
}

/// R50: the flag follows the name of the NEW path (the file Cargo reads after the
/// change). A rename with edits and a new source into the name from another name
/// is flagged, and out of the name it is not, because the new path is no
/// lockfile. The kind follows the new path the same way.
#[test]
fn a_cargo_lock_renamed_into_or_out_of_the_name_follows_the_new_path() {
    let body = |tag: &str, extra: &str| -> Vec<u8> {
        let mut text = format!("version = 3\n# {tag}\n");
        for i in 0..8 {
            text.push_str(&format!(
                "\n[[package]]\nname = \"{tag}{i}\"\nversion = \"1\"\nsource = \"registry+a\"\n"
            ));
        }
        text.push_str(extra);
        text.into_bytes()
    };
    let new_source =
        "\n[[package]]\nname = \"added\"\nversion = \"1\"\nsource = \"registry+evil\"\n";
    let mut repo = RepoBuilder::new();
    repo.write("old/deps.lock", &body("into", ""));
    repo.write("out/Cargo.lock", &body("outof", ""));
    let base = repo.commit("base");
    repo.remove("old/deps.lock");
    repo.write("new/Cargo.lock", &body("into", new_source));
    repo.remove("out/Cargo.lock");
    repo.write("out/deps.lock", &body("outof", new_source));
    let head = repo.commit("move with a new source");
    let s = Scenario { repo, base, head };
    let m = build(&s);
    for path in ["new/Cargo.lock", "out/deps.lock"] {
        let file = m
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .unwrap_or_else(|| panic!("{path}"));
        assert_eq!(file.status, "renamed", "{path}");
    }
    assert_eq!(flags_of(&m, "new/Cargo.lock"), [Flag::LockfileNewSource]);
    assert_eq!(kind_of(&m, "new/Cargo.lock"), ContentKind::Lockfile);
    assert_eq!(flags_of(&m, "out/deps.lock"), []);
    assert_eq!(kind_of(&m, "out/deps.lock"), ContentKind::Code);
    // The verifier agrees, and a forged flag on either is caught.
    review_core::check_conservation(s.repo.path(), &m, &Options::default())
        .expect("the verifier agrees with the engine");
    for (path, flags) in [
        ("new/Cargo.lock", vec![]),
        ("out/deps.lock", vec![Flag::LockfileNewSource]),
    ] {
        let mut lie = m.clone();
        for h in lie.hunks.iter_mut() {
            let file = &lie.files[h.file];
            if file.new_path.as_deref() == Some(path) {
                h.flags.clone_from(&flags);
            }
        }
        match review_core::check_conservation(s.repo.path(), &lie, &Options::default()) {
            Err(Error::Conservation(message)) => {
                assert!(message.starts_with("flags_mismatch"), "{path}: {message}");
            }
            other => panic!("{path}: expected a flags mismatch, got {other:?}"),
        }
    }
}

/// F3 with the meter spent: the later files get the built-in kinds, and a rename
/// out of governance is still governance (the built-in rule applies to the old
/// path too), where the new path alone says prose.
#[test]
fn a_spent_budget_still_files_a_rename_out_of_governance_as_governance() {
    let config = b"version = 1\ngenerated = ['gen/**']\n";
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG, config);
    repo.write("a.rs", b"one\n");
    repo.write("z/AGENTS.md", &twelve("agents", None));
    let base = repo.commit("base");
    repo.write("a.rs", b"one\ntwo\n");
    repo.remove("z/AGENTS.md");
    repo.write("z/notes.md", &twelve("agents", None));
    let head = repo.commit("edit, then move");
    let s = Scenario { repo, base, head };
    let rules = RuleSet::parse(config).expect("parses");
    // The budget covers the first file and trips on the second.
    let first = rules.work_units("a.rs".len()) + rules.generated_units("a.rs".len());
    let m = build_with(&s, &work(first));
    assert_eq!(m.config.error.as_deref(), Some(GLOB_WORK_EXCEEDED));
    assert_eq!(class_of(&m, "z/notes.md").0, Tier::T0);
    assert_eq!(kind_of(&m, "z/notes.md"), ContentKind::Governance);
}
