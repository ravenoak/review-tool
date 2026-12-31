//! Tests of the command line: they run the built binaries as child processes.
//!
//! The child gets an empty environment, so the tool cannot lean on `PATH`, a
//! git configuration or any variable. System git never runs on a repository
//! from here: the fixtures are built by `review-testkit`, and these tests only
//! read them with our own binaries (R17b).

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;

use review_core::escape_text;
use review_testkit::{
    BAD_CONFIG_CODES, RepoBuilder, Scenario, TRAP_SENTINEL, bad_config, bidi, binary_modified,
    config_trap, empty_file_added, hostile_config_entry, hostile_config_parent, hostile_tree_diff,
    mode_only, non_utf8, odd_paths, openable_scenarios, rename_edit, rename_pure, shallow, stack,
    symlink_added, unrelated, with_alternates, with_grafts,
};

const TOOL: &str = env!("CARGO_BIN_EXE_review-tool");
const RVT: &str = env!("CARGO_BIN_EXE_rvt");

struct Out {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Out {
    fn stdout_text(&self) -> &str {
        std::str::from_utf8(&self.stdout).expect("stdout is not UTF-8")
    }
    fn stderr_text(&self) -> &str {
        std::str::from_utf8(&self.stderr).expect("stderr is not UTF-8")
    }
}

/// Runs one of our two binaries. This is test code that starts the program
/// under test, never git and never anything from a reviewed repository, so it
/// is the one place in this crate that may call `Command::new`.
#[allow(clippy::disallowed_methods)]
fn run_in(exe: &str, dir: Option<&Path>, args: &[OsString]) -> Out {
    let mut cmd = Command::new(exe);
    cmd.env_clear().args(args);
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    let out = cmd.output().expect("cannot run the binary");
    Out {
        code: out.status.code(),
        stdout: out.stdout,
        stderr: out.stderr,
    }
}

fn run(args: &[OsString]) -> Out {
    run_in(TOOL, None, args)
}

fn os(parts: &[&str]) -> Vec<OsString> {
    parts.iter().map(OsString::from).collect()
}

fn path_of(s: &Scenario) -> String {
    s.repo
        .path()
        .to_str()
        .expect("temp path is UTF-8")
        .to_owned()
}

/// `<cmd> --repo P --base B --head H` for a scenario, plus `extra`.
fn cmd_args(cmd: &str, s: &Scenario, extra: &[&str]) -> Vec<OsString> {
    let mut args = os(&[
        cmd,
        "--repo",
        &path_of(s),
        "--base",
        &s.base,
        "--head",
        &s.head,
    ]);
    args.extend(os(extra));
    args
}

/// A repository with `old` at `base` and `new` at `head`, one file.
fn two_versions(name: &str, old: &[u8], new: &[u8]) -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(name, old);
    let base = repo.commit("base");
    repo.write(name, new);
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

/// Nothing a terminal would act on: valid UTF-8, and no character that
/// `escape_text` would rewrite, except the line feed that ends a line and the
/// backslash that starts an escape.
fn assert_terminal_safe(what: &str, bytes: &[u8]) {
    let text = std::str::from_utf8(bytes).unwrap_or_else(|e| panic!("{what}: not UTF-8: {e}"));
    for c in text.chars() {
        if c == '\n' || c == '\\' {
            continue;
        }
        let one = c.to_string();
        assert_eq!(
            escape_text(one.as_bytes()),
            one,
            "{what}: raw {c:?} in {text:?}"
        );
    }
}

// ---- model ----

#[test]
fn model_is_byte_identical_across_processes() {
    let s = rename_edit();
    let first = run(&cmd_args("model", &s, &[]));
    let second = run(&cmd_args("model", &s, &[]));
    assert_eq!(first.code, Some(0), "{}", first.stderr_text());
    assert!(!first.stdout.is_empty());
    assert_eq!(first.stdout, second.stdout, "two runs differ");
    assert_eq!(first.stderr, second.stderr);

    // The same history built again in another temp dir: same commit ids, so
    // the same model. No path of the machine is in it.
    let other = rename_edit();
    assert_ne!(s.repo.path(), other.repo.path());
    assert_eq!(s.head, other.head, "the fixture is not deterministic");
    let third = run(&cmd_args("model", &other, &[]));
    assert_eq!(first.stdout, third.stdout, "the model depends on the path");
    assert!(!first.stdout_text().contains(&path_of(&s)));
}

/// R90, I5: the cohorts are the same bytes in two processes. Each process seeds
/// its `HashMap`s differently, so an iteration order that reached the output
/// would show here. The scenario has eight cohorts, one of them ordered by a use.
#[test]
fn output_is_identical_across_two_processes() {
    let s = review_testkit::cohorts();
    let first = run(&cmd_args("model", &s, &[]));
    let second = run(&cmd_args("model", &s, &[]));
    assert_eq!(first.code, Some(0), "{}", first.stderr_text());
    assert_eq!(first.stdout, second.stdout, "two runs differ");
    let text = first.stdout_text();
    let at = text.find("\n  \"cohorts\": [").expect("a cohorts array");
    let end = text[at..]
        .find("\n  \"nodes\"")
        .expect("nodes follow cohorts");
    let ids = text[at..at + end].matches("\"id\":").count();
    assert_eq!(ids, 8, "{}", &text[at..at + end]);
}

/// M3.1, I5: the clause nodes and their ids are the same bytes in two processes
/// and in two builds of the same history. Each process seeds its `HashMap`s
/// differently, so an order that reached the output would show here.
#[test]
fn clause_output_is_identical_across_two_processes() {
    let s = review_testkit::governance_clauses();
    let first = run(&cmd_args("model", &s, &[]));
    let second = run(&cmd_args("model", &s, &[]));
    assert_eq!(first.code, Some(0), "{}", first.stderr_text());
    assert_eq!(first.stdout, second.stdout, "two runs differ");
    let text = first.stdout_text();
    assert_eq!(text.matches("\"kind\": \"clause\"").count(), 16);
    assert_eq!(text.matches("\"kind\": \"in_clause\"").count(), 16);
    // The three reworded paragraphs are pairs (M3.2).
    assert_eq!(text.matches("\"kind\": \"clause_matches\"").count(), 3);
    // The same history built again in another directory: the same ids.
    let other = review_testkit::governance_clauses();
    assert_ne!(s.repo.path(), other.repo.path());
    let third = run(&cmd_args("model", &other, &[]));
    assert_eq!(first.stdout, third.stdout, "the model depends on the path");

    let h = review_testkit::hostile_markdown();
    let one = run(&cmd_args("model", &h, &[]));
    let two = run(&cmd_args("model", &h, &[]));
    assert_eq!(one.code, Some(0), "{}", one.stderr_text());
    assert_eq!(one.stdout, two.stdout);
    assert!(!one.stdout_text().contains("\"kind\": \"clause\""));
}

/// M3.2, I5: the pairs, the states and the edges of `clause_matches` are the
/// same bytes in two processes and in two builds of the same history, and the
/// hostile scenario too. Each process seeds its `HashMap`s differently, so an
/// order that reached the output would show here.
#[test]
fn clause_matches_output_is_identical_across_two_processes() {
    let s = review_testkit::clause_matches();
    let first = run(&cmd_args("model", &s, &[]));
    let second = run(&cmd_args("model", &s, &[]));
    assert_eq!(first.code, Some(0), "{}", first.stderr_text());
    assert_eq!(first.stdout, second.stdout, "two runs differ");
    let text = first.stdout_text();
    assert!(text.matches("\"kind\": \"clause_matches\"").count() >= 8);
    let other = review_testkit::clause_matches();
    assert_ne!(s.repo.path(), other.repo.path());
    let third = run(&cmd_args("model", &other, &[]));
    assert_eq!(first.stdout, third.stdout, "the model depends on the path");

    let h = review_testkit::hostile_clause_matching();
    let one = run(&cmd_args("model", &h, &[]));
    let two = run(&cmd_args("model", &h, &[]));
    assert_eq!(one.code, Some(0), "{}", one.stderr_text());
    assert_eq!(one.stdout, two.stdout, "the hostile model differs");
    assert!(one.stdout_text().contains("\"kind\": \"clause_matches\""));
}

/// M3.3, I5: the wording of the clauses (modal words, classes, rules, signals) is
/// the same bytes in two processes and in two builds of the same history, and the
/// hostile scenario too. Each process seeds its `HashMap`s differently, so an
/// order that reached the output would show here.
#[test]
fn wording_output_is_identical_across_two_processes() {
    let s = review_testkit::wording_changes();
    let first = run(&cmd_args("model", &s, &[]));
    let second = run(&cmd_args("model", &s, &[]));
    assert_eq!(first.code, Some(0), "{}", first.stderr_text());
    assert_eq!(first.stdout, second.stdout, "two runs differ");
    let text = first.stdout_text();
    assert!(text.matches("\"wording\":").count() >= 20);
    assert!(text.contains("\"classes\": [\n"));
    let other = review_testkit::wording_changes();
    assert_ne!(s.repo.path(), other.repo.path());
    let third = run(&cmd_args("model", &other, &[]));
    assert_eq!(first.stdout, third.stdout, "the model depends on the path");

    let h = review_testkit::hostile_wording();
    let one = run(&cmd_args("model", &h, &[]));
    let two = run(&cmd_args("model", &h, &[]));
    assert_eq!(one.code, Some(0), "{}", one.stderr_text());
    assert_eq!(one.stdout, two.stdout, "the hostile model differs");
    assert!(one.stdout_text().contains("\"modals_cut\": true"));
}

/// What the hostile scenario's model holds, in a form a snapshot can show: the
/// counts of its nodes and edges, the states, the files with a reason and what
/// `graph.incomplete` says. The model itself is megabytes.
fn hostile_summary(json: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(json).expect("the model is JSON");
    let list = |key: &str| v[key].as_array().expect("a list").clone();
    let count = |items: &[serde_json::Value], pick: &dyn Fn(&serde_json::Value) -> String| {
        let mut seen: std::collections::BTreeMap<String, usize> = Default::default();
        for i in items {
            *seen.entry(pick(i)).or_default() += 1;
        }
        seen
    };
    let (nodes, edges) = (list("nodes"), list("edges"));
    let mut out = String::new();
    let mut push = |what: &str, map: std::collections::BTreeMap<String, usize>| {
        out.push_str(&format!("{what}:\n"));
        for (k, n) in map {
            out.push_str(&format!("  {k}: {n}\n"));
        }
    };
    push(
        "nodes by path and state",
        count(&nodes, &|n| {
            format!(
                "{} {}",
                n["path"].as_str().unwrap_or(""),
                n["state"].as_str().unwrap_or("")
            )
        }),
    );
    push(
        "edges by kind",
        count(&edges, &|e| e["kind"].as_str().unwrap_or("").to_owned()),
    );
    push(
        "matches by via and relation",
        count(
            &edges
                .iter()
                .filter(|e| e["kind"] == "clause_matches")
                .cloned()
                .collect::<Vec<_>>(),
            &|e| {
                format!(
                    "{} {} ambiguous={}",
                    e["matched"]["via"].as_str().unwrap_or(""),
                    e["matched"]["relation"].as_str().unwrap_or(""),
                    e["matched"]["ambiguous"]
                )
            },
        ),
    );
    push(
        "not analyzed",
        count(&list("not_analyzed"), &|n| {
            format!(
                "{} {}",
                n["path"].as_str().unwrap_or(""),
                n["reason"].as_str().unwrap_or("")
            )
        }),
    );
    out.push_str(&format!("graph.incomplete: {}\n", v["graph"]["incomplete"]));
    out.push_str(&format!("hunks: {}\n", list("hunks").len()));
    out
}

#[test]
fn hostile_clause_matching_summary_snapshot() {
    let out = run(&cmd_args(
        "model",
        &review_testkit::hostile_clause_matching(),
        &[],
    ));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    assert_terminal_safe("hostile_clause_matching", &out.stdout);
    insta::assert_snapshot!(
        "hostile_clause_matching",
        hostile_summary(out.stdout_text())
    );
}

/// What the wording of the hostile scenario holds, for a snapshot: the counts of
/// the clause nodes by file, state and wording (the classes, or `modals` when
/// there is no class, or `none`), then what `hostile_summary` shows.
fn wording_summary(json: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(json).expect("the model is JSON");
    let mut seen: std::collections::BTreeMap<String, usize> = Default::default();
    for n in v["nodes"].as_array().expect("nodes") {
        if n["kind"] != "clause" {
            continue;
        }
        let w = &n["wording"];
        let what = if w.is_null() {
            "none".to_owned()
        } else {
            let classes: Vec<&str> = w["classes"]
                .as_array()
                .expect("classes")
                .iter()
                .filter_map(|c| c.as_str())
                .collect();
            let cut = if w["modals_cut"] == true { " cut" } else { "" };
            format!(
                "classes=[{}] modals={}{cut} signals={}",
                classes.join(","),
                w["modals"].as_array().expect("modals").len(),
                w["signals"].as_array().expect("signals").len()
            )
        };
        let path = n["path"].as_str().unwrap_or("");
        let path = if path.len() > 40 { "<long path>" } else { path };
        *seen
            .entry(format!(
                "{path} {} {}: {what}",
                n["side"].as_str().unwrap_or(""),
                n["state"].as_str().unwrap_or("")
            ))
            .or_default() += 1;
    }
    let mut out = String::from("clause nodes by file, side, state and wording:\n");
    for (k, n) in seen {
        out.push_str(&format!("  {k}: {n}\n"));
    }
    out.push_str(&hostile_summary(json));
    out
}

#[test]
fn hostile_wording_summary_snapshot() {
    let out = run(&cmd_args("model", &review_testkit::hostile_wording(), &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    assert_terminal_safe("hostile_wording", &out.stdout);
    insta::assert_snapshot!("hostile_wording", wording_summary(out.stdout_text()));
}

#[test]
fn model_json_ends_with_single_newline() {
    let out = run(&cmd_args("model", &rename_edit(), &[]));
    assert_eq!(out.code, Some(0));
    assert!(out.stdout.ends_with(b"}\n"), "{:?}", out.stdout_text());
    assert!(!out.stdout.ends_with(b"\n\n"));
}

/// Replaces the analyzer version, which changes with every source edit, so a
/// snapshot does not.
fn redact(json: &str) -> String {
    json.lines()
        .map(|line| {
            if line.trim_start().starts_with("\"analyzer_version\"") {
                "  \"analyzer_version\": \"[redacted]\",".to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// A rename with an edit, a binary file that changes, a file that becomes
/// executable and a new file. All names and text are invented.
fn mixed() -> Scenario {
    let lines = |edit: Option<usize>| -> Vec<u8> {
        (1..=12)
            .map(|i| match edit {
                Some(n) if n == i => format!("guide line {i} REVISED\n"),
                _ => format!("guide line {i}\n"),
            })
            .collect::<String>()
            .into_bytes()
    };
    let mut repo = RepoBuilder::new();
    repo.write("docs/guide.md", &lines(None));
    repo.write("assets/logo.bin", b"\x00\x01\x02logo-v1");
    repo.write("tools/run.sh", b"#!/bin/sh\necho start\n");
    repo.write("src/keep.rs", b"fn main() {}\n");
    let base = repo.commit("base");
    repo.remove("docs/guide.md");
    repo.write("docs/handbook.md", &lines(Some(5)));
    repo.write("assets/logo.bin", b"\x00\x01\x02logo-v2");
    repo.chmod_x("tools/run.sh");
    repo.write("src/added.rs", b"pub fn added() {}\n");
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

#[test]
fn model_snapshots() {
    for (name, scenario) in [
        ("mixed", mixed()),
        ("odd_paths", odd_paths()),
        ("bidi", bidi()),
        (
            "governance_and_config_change",
            review_testkit::governance_and_config_change(),
        ),
        (
            "lockfile_and_generated",
            review_testkit::lockfile_and_generated(),
        ),
        ("parse_reasons", review_testkit::parse_reasons()),
        ("whitespace_changes", review_testkit::whitespace_changes()),
        (
            "mechanical_group_with_deviant",
            review_testkit::mechanical_group_with_deviant(),
        ),
        ("moved_items", review_testkit::moved_items()),
        ("symbols", review_testkit::symbols()),
        ("uses", review_testkit::uses()),
        ("test_links", review_testkit::test_links()),
        ("test_links_py", review_testkit::test_links_py()),
        ("cohorts", review_testkit::cohorts()),
        ("governance_clauses", review_testkit::governance_clauses()),
        ("hostile_markdown", review_testkit::hostile_markdown()),
        ("clause_matches", review_testkit::clause_matches()),
        ("wording_changes", review_testkit::wording_changes()),
    ] {
        let out = run(&cmd_args("model", &scenario, &[]));
        assert_eq!(out.code, Some(0), "{name}: {}", out.stderr_text());
        // The JSON holds no raw control or invisible character (I3).
        assert_terminal_safe(name, &out.stdout);
        insta::assert_snapshot!(name, redact(out.stdout_text()));
    }
}

/// F5: the three parse reasons are notes in `raw` (R59): each file keeps its
/// plain diff hunks and the output names the reason on a `# note:` line. A long
/// line (the 64 KiB hostile file) is shown by its length, so the snapshot is
/// readable.
#[test]
fn raw_snapshot_of_the_parse_reasons() {
    let out = run(&cmd_args("raw", &review_testkit::parse_reasons(), &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    assert_terminal_safe("raw parse_reasons", &out.stdout);
    let text: String = out
        .stdout_text()
        .lines()
        .map(|l| {
            if l.len() > 200 {
                format!("{}[line of {} bytes]\n", &l[..24], l.len())
            } else {
                format!("{l}\n")
            }
        })
        .collect();
    insta::assert_snapshot!("raw_parse_reasons", text);
}

// ---- check ----

#[test]
fn check_passes_with_exit_0() {
    let out = run(&cmd_args("check", &rename_edit(), &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    assert_eq!(
        out.stdout_text(),
        "conservation: ok (1 files, 1 hunks, 0 not analyzed)\n"
    );

    // Every scenario the repository opens passes, except the one with no merge
    // base, which is a usage error (exit 2), not a failed check.
    let mut seen = 0;
    for (name, scenario) in openable_scenarios() {
        let out = run(&cmd_args("check", &scenario, &[]));
        let want = if name == "unrelated" { 2 } else { 0 };
        assert_eq!(out.code, Some(want), "{name}: {}", out.stderr_text());
        seen += 1;
    }
    assert!(seen >= 30, "the registry shrank: {seen}");
}

#[test]
fn repo_defaults_to_the_current_directory() {
    let s = rename_edit();
    let with_flag = run(&cmd_args("model", &s, &[]));
    let args = os(&["model", "--base", &s.base, "--head", &s.head]);
    let from_cwd = run_in(TOOL, Some(s.repo.path()), &args);
    assert_eq!(from_cwd.code, Some(0), "{}", from_cwd.stderr_text());
    assert_eq!(from_cwd.stdout, with_flag.stdout);
}

// ---- usage and environment errors ----

/// Exit 2, nothing on stdout, and a message on stderr that starts with
/// `error: `.
fn assert_usage_error(what: &str, args: &[OsString]) -> Out {
    let out = run(args);
    assert_eq!(out.code, Some(2), "{what}: {}", out.stderr_text());
    assert!(
        out.stdout.is_empty(),
        "{what}: stdout holds {:?}",
        out.stdout
    );
    assert!(
        out.stderr_text().starts_with("error: "),
        "{what}: {}",
        out.stderr_text()
    );
    assert_terminal_safe(what, &out.stderr);
    out
}

/// R34: a lying entry in the diff degrades that file. `model`, `check` and
/// `raw` all exit 0, not 2, and say what was not analyzed.
#[test]
fn a_lying_entry_in_the_diff_exits_0() {
    let s = hostile_tree_diff();
    let model = run(&cmd_args("model", &s, &[]));
    assert_eq!(model.code, Some(0), "{}", model.stderr_text());
    let json: serde_json::Value = serde_json::from_slice(&model.stdout).expect("JSON");
    let listed: Vec<(&str, &str)> = json["not_analyzed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["path"].as_str().unwrap(), n["reason"].as_str().unwrap()))
        .collect();
    assert_eq!(
        listed,
        [
            ("fake_blob", "bad_object"),
            ("fake_dir", "bad_object"),
            ("moved", "bad_object")
        ]
    );

    let check = run(&cmd_args("check", &s, &[]));
    assert_eq!(check.code, Some(0), "{}", check.stderr_text());
    assert_eq!(
        check.stdout_text(),
        "conservation: ok (6 files, 6 hunks, 3 not analyzed)\n"
    );

    let raw = run(&cmd_args("raw", &s, &[]));
    assert_eq!(raw.code, Some(0), "{}", raw.stderr_text());
    let text = raw.stdout_text();
    assert_eq!(
        text.matches("# not analyzed: bad_object\n").count(),
        3,
        "{text}"
    );
    // The rest of the range is still shown.
    assert!(text.contains("+TWO\n"), "{text}");
    assert!(text.contains("+BETA\n"), "{text}");
    assert!(text.contains("-inside\n"), "{text}");
}

/// R34: a lying entry on the config path of the rules commit is an error
/// (exit 2) for `model` and `check`, not a model built on built-in rules.
#[test]
fn a_lying_config_entry_is_an_error_for_model_and_check() {
    let s = hostile_config_entry();
    for cmd in ["model", "check"] {
        let out = assert_usage_error(cmd, &cmd_args(cmd, &s, &[]));
        assert!(
            out.stderr_text().contains("a tree, not a blob"),
            "{cmd}: {}",
            out.stderr_text()
        );
    }
}

/// The same for a lying directory that holds the config file.
#[test]
fn a_lying_config_directory_is_an_error_for_model_and_check() {
    let s = hostile_config_parent();
    for cmd in ["model", "check"] {
        let out = assert_usage_error(cmd, &cmd_args(cmd, &s, &[]));
        assert!(
            out.stderr_text().contains("a blob, not a tree"),
            "{cmd}: {}",
            out.stderr_text()
        );
    }
}

#[test]
fn usage_errors_exit_2() {
    let s = rename_edit();
    let p = path_of(&s);

    assert_usage_error(
        "missing --base",
        &os(&["model", "--repo", &p, "--head", &s.head]),
    );
    assert_usage_error(
        "missing --head",
        &os(&["model", "--repo", &p, "--base", &s.base]),
    );
    assert_usage_error("no subcommand", &[]);
    assert_usage_error("unknown subcommand", &os(&["frobnicate"]));
    assert_usage_error("unknown flag", &os(&["model", "--frobnicate"]));
    assert_usage_error(
        "raw has no --rules",
        &cmd_args("raw", &s, &["--rules", &s.base]),
    );
    assert_usage_error(
        "bad base",
        &os(&[
            "model",
            "--repo",
            &p,
            "--base",
            "no-such-rev",
            "--head",
            &s.head,
        ]),
    );
    assert_usage_error(
        "bad head",
        &os(&[
            "check",
            "--repo",
            &p,
            "--base",
            &s.base,
            "--head",
            "no-such-rev",
        ]),
    );
    assert_usage_error(
        "bad rules",
        &cmd_args("model", &s, &["--rules", "no-such-rev"]),
    );
    assert_usage_error(
        "a tree is not a commit",
        &cmd_args("check", &s, &["--rules", "HEAD^{tree}"]),
    );
    assert_usage_error(
        "repository path missing",
        &os(&[
            "model",
            "--repo",
            "/no/such/dir/at/all",
            "--base",
            "a",
            "--head",
            "b",
        ]),
    );

    // A directory that is not a repository (inside a fixture's directory, and
    // nothing is discovered upward).
    let holder = RepoBuilder::new();
    let plain = holder.path().join("plain");
    std::fs::create_dir(&plain).expect("cannot create a directory");
    assert_usage_error(
        "not a repository",
        &os(&[
            "model",
            "--repo",
            plain.to_str().expect("UTF-8"),
            "--base",
            "a",
            "--head",
            "b",
        ]),
    );

    // Refused repositories and unrelated histories, on every command.
    for (name, scenario) in [
        ("alternates", with_alternates()),
        ("shallow", shallow()),
        ("grafts", with_grafts()),
        ("unrelated", unrelated()),
    ] {
        for cmd in ["model", "raw", "check"] {
            assert_usage_error(&format!("{name} {cmd}"), &cmd_args(cmd, &scenario, &[]));
        }
    }
}

#[test]
fn flag_like_revisions_are_usage_errors() {
    // The trap creates its sentinel if anything runs a program named by the
    // repository. Nothing may, and no value may reach git as an option.
    let s = config_trap();
    let p = path_of(&s);
    for flag in ["--base", "--head", "--rules"] {
        for value in ["--upload-pack=x", "-h", "-", "-x", "--"] {
            let mut args = os(&["model", "--repo", &p]);
            for (name, good) in [("--base", &s.base), ("--head", &s.head)] {
                if name == flag {
                    args.push(format!("{name}={value}").into());
                } else {
                    args.extend(os(&[name, good]));
                }
            }
            if flag == "--rules" {
                args.push(format!("--rules={value}").into());
            }
            // The CLI's own check refuses the value, and clap says so. Core
            // refuses it too (`cannot use ... as a commit`), so only this
            // message shows that the CLI's check is there (#24).
            let out = assert_usage_error(&format!("{flag}={value}"), &args);
            let want = format!(
                "invalid value '{value}' for '{flag} <REV>': a revision cannot start with '-'"
            );
            assert!(
                out.stderr_text().contains(&want),
                "{flag}={value}: {}",
                out.stderr_text()
            );
        }
    }
    // The value as a separate argument, and after `--`.
    assert_usage_error(
        "separate value",
        &os(&[
            "model",
            "--repo",
            &p,
            "--base",
            "--upload-pack=x",
            "--head",
            &s.head,
        ]),
    );
    assert_usage_error(
        "after --",
        &os(&["model", "--repo", &p, "--", "--base", &s.base]),
    );
    assert!(!s.repo.path().join(TRAP_SENTINEL).exists(), "something ran");
}

#[test]
fn stderr_escapes_hostile_error_text() {
    // Since #24 every case below holds a control character (ESC or a line
    // feed) and is refused by the CLI before clap or core see it, with a
    // message that shows the argument escaped. What core builds from text that
    // is not a control character is covered by `an_error_is_escaped_once`.
    let s = rename_edit();
    let p = path_of(&s);
    let hostile = "\u{1b}[31m\u{202e}y";
    // ESC, a byte that is not UTF-8, and a newline.
    let bytes_arg = |prefix: &str| {
        let mut v = prefix.as_bytes().to_vec();
        v.extend_from_slice(b"\x1b[2J\xff\nerror: forged");
        OsStr::from_bytes(&v).to_owned()
    };

    let cases: Vec<(&str, Vec<OsString>)> = vec![
        // The message is built by clap and echoes the argument.
        ("unknown flag", os(&["model", &format!("--{hostile}")])),
        ("unknown subcommand", os(&[hostile])),
        // The message is built by this crate and echoes the value.
        (
            "flag-like base",
            os(&["model", &format!("--base=-{hostile}")]),
        ),
        // The message is built by core.
        (
            "bad base",
            os(&[
                "model",
                "--repo",
                &p,
                &format!("--base={hostile}"),
                "--head",
                &s.head,
            ]),
        ),
        (
            "bad repo",
            os(&[
                "model",
                &format!("--repo={p}/{hostile}"),
                "--base",
                "a",
                "--head",
                "b",
            ]),
        ),
        // Not UTF-8 at all.
        ("bytes", vec!["model".into(), bytes_arg("--base=")]),
        ("bytes flag", vec!["model".into(), bytes_arg("--")]),
    ];
    for (what, args) in cases {
        let out = assert_usage_error(what, &args);
        let text = out.stderr_text();
        assert!(!text.contains('\u{202e}'), "{what}: {text}");
        assert!(!text.contains('\u{1b}'), "{what}: {text}");
    }
    // The text is shown, not dropped.
    for args in [
        os(&["model", &format!("--{hostile}")]),
        os(&["model", &format!("--base=-{hostile}")]),
    ] {
        let out = assert_usage_error("shown", &args);
        assert!(
            out.stderr_text().contains("\\x1b[31m\\u{202e}y"),
            "{}",
            out.stderr_text()
        );
    }
}

/// #18: core escapes the text of its errors, and the CLI prints it as it is.
/// U+202E is not a control character, so it reaches core, which shows it as
/// `\u{202e}`. One backslash, not two. Text that clap builds (an unknown flag,
/// or the message of this crate's own value parser) echoes the argument and is
/// escaped exactly once, by the CLI.
#[test]
fn an_error_is_escaped_once() {
    let s = rename_edit();
    let p = path_of(&s);
    let out = assert_usage_error(
        "core error",
        &os(&[
            "model",
            "--repo",
            &p,
            "--base=\u{202e}nope",
            "--head",
            &s.head,
        ]),
    );
    let text = out.stderr_text();
    assert!(
        text.contains("cannot use \\u{202e}nope as a commit"),
        "{text}"
    );

    // ESC and a line feed are refused before clap runs (#24). A character
    // that is not a control character passes that check and reaches clap, which
    // builds the message and echoes it: the CLI escapes that text once. Each
    // case is shown as an escape, never raw and never doubled (F1).
    for (c, shown) in [
        ('\u{202e}', "\\u{202e}"),
        ('\u{2028}', "\\u{2028}"),
        ('\u{200b}', "\\u{200b}"),
    ] {
        // clap's unknown flag echoes the argument.
        let out = assert_usage_error("clap flag", &os(&["model", &format!("--x{c}y")]));
        let text = out.stderr_text();
        assert!(text.contains(&format!("--x{shown}y")), "{text}");
        assert!(!text.contains(c), "raw {c:?}: {text:?}");
        assert!(!text.contains(&format!("\\{shown}")), "doubled: {text}");
        // The value parser of this crate (`revision`) fails, and clap wraps its
        // message and the value.
        let out = assert_usage_error("revision()", &os(&["model", &format!("--base=-{c}y")]));
        let text = out.stderr_text();
        assert!(
            text.contains(&format!(
                "invalid value '-{shown}y' for '--base <REV>': a revision cannot start with '-'"
            )),
            "{text}"
        );
        assert!(!text.contains(c), "raw {c:?}: {text:?}");
        assert!(!text.contains(&format!("\\{shown}")), "doubled: {text}");
    }
}

#[test]
fn stdout_is_empty_on_error() {
    let s = rename_edit();
    for cmd in ["model", "raw", "check"] {
        for bad in ["no-such-rev", "--upload-pack=x", ""] {
            let mut args = cmd_args(cmd, &s, &[]);
            let i = args.iter().position(|a| a == "--base").expect("--base") + 1;
            args[i] = format!("--base={bad}").into();
            args.remove(i - 1);
            let out = run(&args);
            assert_eq!(out.code, Some(2), "{cmd} {bad:?}: {}", out.stderr_text());
            assert!(out.stdout.is_empty(), "{cmd} {bad:?}: {:?}", out.stdout);
        }
    }
}

#[test]
fn help_lists_the_exit_codes() {
    for flag in ["--help", "-h"] {
        let out = run(&os(&[flag]));
        assert_eq!(out.code, Some(0));
        assert!(out.stderr.is_empty());
        let help = out.stdout_text();
        for line in [
            "0  success",
            "1  conservation failure",
            "2  usage or environment error",
        ] {
            assert!(help.contains(line), "{flag}: no line {line:?} in {help}");
        }
        for word in ["model", "raw", "check"] {
            assert!(help.contains(word), "{flag}: no {word}");
        }
    }
    // Revisions are resolved once, to ids, and the ids are recorded.
    let out = run(&os(&["--help"]));
    assert!(
        out.stdout_text().contains("resolved once"),
        "{}",
        out.stdout_text()
    );
}

/// The usage line of help is the name the program is called by, from a fixed
/// set, never `argv[0]` as typed (#24). `--help` goes to stdout, so a control
/// byte in `argv[0]` would reach the terminal unescaped.
#[test]
fn help_names_the_program_by_a_fixed_name() {
    use std::os::unix::process::CommandExt;
    let hostile = "evil\u{1b}[31mname";
    for (exe, arg0, want) in [
        (TOOL, hostile, "Usage: review-tool "),
        (RVT, hostile, "Usage: review-tool "),
        (TOOL, "/some/dir/rvt", "Usage: rvt "),
        (RVT, "rvt", "Usage: rvt "),
        (TOOL, "review-tool", "Usage: review-tool "),
    ] {
        #[allow(clippy::disallowed_methods)]
        let out = Command::new(exe)
            .env_clear()
            .arg0(arg0)
            .arg("--help")
            .output()
            .expect("cannot run the binary");
        let text = String::from_utf8(out.stdout).expect("UTF-8");
        assert_eq!(out.status.code(), Some(0), "{arg0:?}");
        assert!(text.contains(want), "{arg0:?}: {text}");
        assert!(!text.contains('\u{1b}'), "{arg0:?}: {text:?}");
    }
}

/// A control character in an argument is refused before clap sees it, so that
/// clap cannot echo it into a forged line (#24). One line on stderr, exit 2.
#[test]
fn a_control_character_in_an_argument_is_refused_in_one_line() {
    let s = rename_edit();
    let p = path_of(&s);
    let bytes = |b: &[u8]| OsStr::from_bytes(b).to_owned();
    let cases: Vec<(&str, Vec<OsString>)> = vec![
        (
            "newline in a value",
            os(&[
                "model",
                "--repo",
                &p,
                "--base",
                "a\nerror: forged",
                "--head",
                "b",
            ]),
        ),
        ("newline in a flag", os(&["model", "--x\nerror: forged"])),
        ("escape", os(&["model", "--base=\u{1b}[2J", "--head", "b"])),
        ("tab", os(&["model", "--base=a\tb"])),
        ("delete", os(&["model", "--base=a\u{7f}b"])),
        ("c1", os(&["model", "--base=a\u{85}b"])),
        ("a subcommand", os(&["mod\nel"])),
        ("with --help", os(&["--help", "x\ny"])),
        (
            "not UTF-8",
            vec!["model".into(), bytes(b"--base=\xff\x1b[2J")],
        ),
    ];
    for (what, args) in cases {
        let out = assert_usage_error(what, &args);
        let text = out.stderr_text();
        assert_eq!(text.lines().count(), 1, "{what}: {text:?}");
        assert!(text.ends_with('\n'), "{what}: {text:?}");
        assert!(text.contains("control character"), "{what}: {text:?}");
    }
    // The argument is shown, escaped, and a plain argument is not touched.
    let out = assert_usage_error("shown", &os(&["model", "--base=a\u{1b}b"]));
    assert!(
        out.stderr_text().contains("--base=a\\x1bb"),
        "{}",
        out.stderr_text()
    );
    // A non-ASCII, non-control argument still goes to clap.
    let out = run(&os(&["model", "--base=h\u{e9}llo"]));
    assert!(!out.stderr_text().contains("control character"));
}

/// The control-character check reads the argument as lossy UTF-8, so a C1
/// control next to a byte that is not UTF-8 is still found (F2).
#[test]
fn a_c1_control_next_to_invalid_utf8_is_refused() {
    let bytes = |b: &[u8]| OsStr::from_bytes(b).to_owned();
    for (what, arg) in [
        ("c1 then invalid", &b"--base=/x\xc2\x9b\xff"[..]),
        ("invalid then c1", &b"--base=\xff\xc2\x85y"[..]),
    ] {
        let out = assert_usage_error(what, &["model".into(), bytes(arg)]);
        let text = out.stderr_text();
        assert_eq!(text.lines().count(), 1, "{what}: {text:?}");
        assert!(text.contains("control character"), "{what}: {text:?}");
    }
    // Invalid UTF-8 alone is not a control character: clap sees it.
    let out = run(&["model".into(), bytes(b"--base=\xff")]);
    assert!(!out.stderr_text().contains("control character"));
}

/// Every subcommand's help has the exit-code table and the note that each
/// revision is resolved once (#24). So has `--version`, which names the program.
#[test]
fn subcommand_help_has_the_exit_codes_and_the_resolved_once_note() {
    for sub in ["model", "raw", "check"] {
        for flag in ["--help", "-h"] {
            let out = run(&os(&[sub, flag]));
            assert_eq!(out.code, Some(0), "{sub} {flag}");
            assert!(out.stderr.is_empty());
            let help = out.stdout_text();
            for line in [
                "Exit codes:",
                "0  success",
                "1  conservation failure",
                "2  usage or environment error",
                "resolved once",
            ] {
                assert!(help.contains(line), "{sub} {flag}: no {line:?} in {help}");
            }
        }
    }
}

#[test]
fn version_names_the_program_and_its_version() {
    let version = env!("CARGO_PKG_VERSION");
    for (exe, name) in [(TOOL, "review-tool"), (RVT, "rvt")] {
        for flag in ["--version", "-V"] {
            let out = run_in(exe, None, &os(&[flag]));
            assert_eq!(out.code, Some(0), "{name} {flag}: {}", out.stderr_text());
            assert!(out.stderr.is_empty());
            assert_eq!(out.stdout_text(), format!("{name} {version}\n"), "{flag}");
        }
    }
}

// ---- the provenance line on stderr ----

fn oids(model: &serde_json::Value) -> (String, String, String, Vec<String>) {
    let text = |v: &serde_json::Value| v.as_str().expect("a string").to_owned();
    (
        text(&model["revisions"]["base"]),
        text(&model["revisions"]["head"]),
        text(&model["revisions"]["merge_base"]),
        model["rules"]["oids"]
            .as_array()
            .expect("an array")
            .iter()
            .map(text)
            .collect(),
    )
}

/// A config that exists but is not applied is said on stderr, one line after the
/// provenance line, with its code (R42). A good config adds no line.
#[test]
fn a_rejected_config_is_said_on_stderr() {
    for code in BAD_CONFIG_CODES {
        for command in ["model", "check"] {
            let out = run(&cmd_args(command, &bad_config(code), &[]));
            assert_eq!(out.code, Some(0), "{code} {command}: {}", out.stderr_text());
            let lines: Vec<&str> = out.stderr_text().lines().collect();
            assert_eq!(lines.len(), 2, "{code} {command}: {:?}", out.stderr_text());
            assert!(lines[0].starts_with("base="), "{code}: {}", lines[0]);
            assert_eq!(lines[1], format!("config: {code} (built-in rules apply)"));
        }
    }
    let good = run(&cmd_args("model", &stack(), &[]));
    assert_eq!(
        good.stderr_text().lines().count(),
        1,
        "{}",
        good.stderr_text()
    );
    // A scenario whose config is valid and applied prints the provenance line only.
    let governed = run(&cmd_args(
        "model",
        &review_testkit::governance_and_config_change(),
        &[],
    ));
    assert_eq!(governed.stderr_text().lines().count(), 1);
}

#[test]
fn rules_line_on_stderr() {
    let s = stack();
    let trunk = s.repo.git(&["rev-parse", "trunk"]).trim().to_owned();

    for (extra, how) in [
        (vec![], "from --base"),
        (vec!["--rules", "trunk"], "explicit"),
    ] {
        let model_out = run(&cmd_args("model", &s, &extra));
        assert_eq!(model_out.code, Some(0), "{}", model_out.stderr_text());
        let model: serde_json::Value = serde_json::from_slice(&model_out.stdout).expect("JSON");
        let (base, head, merge_base, rules) = oids(&model);
        // R41: the rules commit, then the merge base (which is `base` here, so
        // without --rules it is not repeated).
        assert_eq!(rules.len(), if how == "explicit" { 2 } else { 1 });
        let want = format!(
            "base={base} head={head} merge_base={merge_base} rules={} ({how})\n",
            rules.join(",")
        );
        assert_eq!(model_out.stderr_text(), want);
        if how == "explicit" {
            assert_eq!(rules[0], trunk, "--rules names the trunk");
            assert_ne!(rules[0], base);
            assert_eq!(rules[1], merge_base);
        } else {
            assert_eq!(rules[0], base, "the rules default to --base");
        }
        // The line comes with `check` and with `raw` (which takes no --rules).
        for cmd in ["raw", "check"] {
            if cmd == "raw" && !extra.is_empty() {
                continue;
            }
            let out = run(&cmd_args(cmd, &s, &extra));
            assert_eq!(out.code, Some(0), "{cmd}: {}", out.stderr_text());
            assert_eq!(out.stderr_text(), want, "{cmd}");
        }
    }
    // The line holds the ids that were resolved, not the names that were typed.
    assert!(
        !run(&cmd_args("model", &s, &["--rules", "trunk"]))
            .stderr_text()
            .contains("trunk")
    );
}

#[test]
fn rvt_alias_matches() {
    let s = rename_edit();
    for cmd in ["model", "raw", "check"] {
        let args = cmd_args(cmd, &s, &[]);
        let long = run_in(TOOL, None, &args);
        let short = run_in(RVT, None, &args);
        assert_eq!(long.code, Some(0), "{}", long.stderr_text());
        assert_eq!(short.code, long.code);
        assert_eq!(short.stdout, long.stdout, "{cmd}");
        assert_eq!(short.stderr, long.stderr, "{cmd}");
    }
}

// ---- raw ----

#[test]
fn raw_escapes_control_bytes() {
    let odd: &[&str] = &["a\\x0ab", "esc\\x1bn", "bad\\xffn"];
    let bidi_parts: &[&str] = &["bidi\\u{202e}name.txt", "admin\\u{202e}"];
    for (name, s, shown) in [
        ("odd_paths", odd_paths(), odd),
        ("bidi", bidi(), bidi_parts),
    ] {
        let out = run(&cmd_args("raw", &s, &[]));
        assert_eq!(out.code, Some(0), "{name}: {}", out.stderr_text());
        for b in &out.stdout {
            assert!(*b >= 0x20 || *b == b'\n', "{name}: control byte {b:#x}");
            assert_ne!(*b, 0x7f);
        }
        assert_terminal_safe(name, &out.stdout);
        for part in shown {
            assert!(
                out.stdout_text().contains(part),
                "{name}: no {part:?} in {}",
                out.stdout_text()
            );
        }
    }
}

#[test]
fn raw_prints_binary_files_differ() {
    let out = run(&cmd_args("raw", &binary_modified(), &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    let text = out.stdout_text();
    assert!(text.lines().any(|l| l == "Binary files differ"), "{text}");
    assert!(text.contains("--- a/blob.bin\n+++ b/blob.bin\n"), "{text}");
    assert!(!text.contains("@@"), "{text}");
}

#[test]
fn raw_one_based_hunk_headers() {
    let numbered = |f: &dyn Fn(usize) -> Option<String>| -> Vec<u8> {
        (1..=10).filter_map(f).collect::<String>().into_bytes()
    };
    let old = numbered(&|i| Some(format!("l{i}\n")));
    // Line 3 is replaced, a line goes in after line 5, and line 9 is removed.
    let new = numbered(&|i| match i {
        3 => Some("X3\n".into()),
        5 => Some("l5\nINS\n".into()),
        9 => None,
        _ => Some(format!("l{i}\n")),
    });
    let mut s = two_versions("f.txt", &old, &new);
    s.repo.write("added.txt", b"one\ntwo\n");
    s.head = s.repo.commit("add a file");

    let out = run(&cmd_args("raw", &s, &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    let want = "\
--- /dev/null
+++ b/added.txt
# new file mode 100644
@@ -0,0 +1,2 @@
+one
+two
--- a/f.txt
+++ b/f.txt
@@ -3,1 +3,1 @@
-l3
+X3
@@ -5,0 +6,1 @@
+INS
@@ -9,1 +9,0 @@
-l9
";
    assert_eq!(out.stdout_text(), want);
}

#[test]
fn raw_no_newline_marker() {
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", b"keep\nlast");
    repo.write("b.txt", b"one\ntwo\n");
    repo.write("c.txt", b"one\ntwo");
    let base = repo.commit("base");
    repo.write("a.txt", b"keep\nlast changed");
    repo.write("b.txt", b"one\ntwo");
    repo.write("c.txt", b"one\ntwo\n");
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };

    let out = run(&cmd_args("raw", &s, &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    let want = "\
--- a/a.txt
+++ b/a.txt
@@ -2,1 +2,1 @@
-last
\\ No newline at end of file
+last changed
\\ No newline at end of file
--- a/b.txt
+++ b/b.txt
@@ -2,1 +2,1 @@
-two
+two
\\ No newline at end of file
--- a/c.txt
+++ b/c.txt
@@ -2,1 +2,1 @@
-two
\\ No newline at end of file
+two
";
    assert_eq!(out.stdout_text(), want);
}

/// Decisions, in one place:
/// - A tab in a line is written as `\x09`, like every other control byte, so
///   there is one escape scheme and no raw TAB in the output.
/// - A line that starts with a combining mark would draw on the `+` or `-`
///   before it, so a leading mark of a combining block is written as `\u{..}`.
///   A mark inside a line is left alone (it is how "x" plus an accent is spelt).
#[test]
fn raw_tab_and_combining_mark_decisions() {
    let s = two_versions(
        "t.txt",
        b"plain\n",
        "a\tb\n\u{301}lead\nx\u{301}mid\n\u{20d0}box\n\tindent\n".as_bytes(),
    );
    let out = run(&cmd_args("raw", &s, &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    let text = out.stdout_text();
    assert!(!text.contains('\t'), "a raw tab: {text:?}");
    assert!(text.contains("\n+a\\x09b\n"), "{text:?}");
    assert!(text.contains("\n+\\x09indent\n"), "{text:?}");
    assert!(text.contains("\n+\\u{301}lead\n"), "{text:?}");
    assert!(text.contains("\n+\\u{20d0}box\n"), "{text:?}");
    assert!(
        text.contains("\n+x\u{301}mid\n"),
        "a mark inside a line is kept: {text:?}"
    );
    assert!(!text.contains("+\u{301}"));
}

/// #6: every leading combining mark is escaped after the `+` or `-`, from the
/// full Mn, Mc and Me tables and not a list of blocks: a Thai vowel sign, a
/// Devanagari vowel sign, a grave accent and an enclosing circle. A plain
/// letter at the start is not.
#[test]
fn raw_escapes_every_leading_combining_mark() {
    let s = two_versions(
        "m.txt",
        b"old\n",
        "\u{e31}thai\n\u{93e}deva\n\u{300}grave\n\u{20dd}circle\nletter\n".as_bytes(),
    );
    let out = run(&cmd_args("raw", &s, &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    let text = out.stdout_text();
    for want in [
        "\n+\\u{e31}thai\n",
        "\n+\\u{93e}deva\n",
        "\n+\\u{300}grave\n",
        "\n+\\u{20dd}circle\n",
        "\n+letter\n",
    ] {
        assert!(text.contains(want), "{want:?} in {text:?}");
    }
    for mark in ['\u{e31}', '\u{93e}', '\u{300}', '\u{20dd}'] {
        assert!(
            !text.contains(&format!("+{mark}")),
            "a bare leading mark U+{:04X}: {text:?}",
            mark as u32
        );
    }
}

#[test]
fn raw_describes_files_without_line_changes() {
    let text_of = |s: &Scenario| {
        let out = run(&cmd_args("raw", s, &[]));
        assert_eq!(out.code, Some(0), "{}", out.stderr_text());
        out.stdout_text().to_owned()
    };
    let t = text_of(&rename_pure());
    assert!(
        t.contains("--- a/a.txt\n+++ b/renamed_a.txt\n# renamed (similarity 100%)\n"),
        "{t}"
    );
    assert!(!t.contains("@@"));

    let t = text_of(&mode_only());
    assert!(t.contains("# mode 100644 -> 100755\n"), "{t}");
    assert!(t.contains("# no line changes\n"), "{t}");

    let t = text_of(&empty_file_added());
    assert!(t.contains("--- /dev/null\n+++ b/empty.txt\n"), "{t}");
    assert!(t.contains("# new file mode 100644\n# empty file\n"), "{t}");

    let t = text_of(&symlink_added());
    assert!(t.contains("# not analyzed: symlink, plain diff\n"), "{t}");

    // Text that is not UTF-8 keeps its hunks, with a note, and the byte is
    // shown as an escape.
    let t = text_of(&non_utf8());
    assert!(t.contains("# note: non_utf8\n"), "{t}");
    assert!(t.contains("@@ "), "{t}");
    // A byte that is not UTF-8 inside a changed line is shown as an escape.
    let t = text_of(&two_versions("l.txt", b"caf\xe9\n", b"caf\xe9 au lait\n"));
    assert!(t.contains("\n-caf\\xe9\n+caf\\xe9 au lait\n"), "{t}");
}

#[test]
fn raw_lists_a_file_over_the_cap_without_reading_it() {
    // Over the default cap of 1 MiB on both sides: listed, not read.
    let big = vec![b'x'; 1024 * 1024 + 1];
    let s = two_versions("big.txt", &big, &[big.as_slice(), b"y"].concat());
    let out = run(&cmd_args("raw", &s, &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    assert!(
        out.stdout_text().contains("# not analyzed: too_large\n"),
        "{}",
        out.stdout_text()
    );
    assert!(out.stdout.len() < 1000);
}

/// C1, end to end: a file with more hunks than the cap used to hide every
/// later file from `raw`, and `check` said nothing about it.
#[test]
fn raw_shows_what_the_hunk_cap_degraded_and_check_counts_it() {
    // 12,000 lines, every other one changed: 6,000 hunks, over the 5,000 cap.
    let lines = |upper: bool| -> Vec<u8> {
        (0..12_000)
            .map(|i| {
                if upper && i % 2 == 1 {
                    format!("LINE {i}\n")
                } else {
                    format!("line {i}\n")
                }
            })
            .collect::<String>()
            .into_bytes()
    };
    let mut repo = RepoBuilder::new();
    repo.write("a_many.txt", &lines(false));
    repo.write("zz_auth.py", b"zz old\n");
    let base = repo.commit("base");
    repo.write("a_many.txt", &lines(true));
    repo.write("zz_auth.py", b"zz new: backdoor()\n");
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };

    let out = run(&cmd_args("raw", &s, &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    let text = out.stdout_text();
    assert!(
        text.contains("# not analyzed: hunk_cap_exceeded, plain diff\n"),
        "{}",
        &text[..text.len().min(400)]
    );
    assert!(
        text.contains("\n+zz new: backdoor()\n"),
        "the later file is hidden"
    );
    assert!(text.contains("\n+LINE 11999\n"));
    assert_eq!(text.matches("\n@@ ").count(), 6001);

    let out = run(&cmd_args("check", &s, &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    // Two files, both degraded.
    assert_eq!(
        out.stdout_text(),
        "conservation: ok (2 files, 2 hunks, 2 not analyzed)\n"
    );
}

#[test]
fn check_counts_the_files_not_analyzed() {
    let out = run(&cmd_args("check", &symlink_added(), &[]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    assert_eq!(
        out.stdout_text(),
        "conservation: ok (1 files, 1 hunks, 1 not analyzed)\n"
    );
}

/// R32: `raw` that could not show a file in full exits nonzero, after it has
/// printed everything and marked the file. The blob of a symlink is not read
/// to build the model, so a loose object whose zlib data is damaged at its end (the
/// header still decodes) fails only when `raw` reads it for the plain diff.
#[test]
fn raw_exits_2_when_a_file_could_not_be_shown() {
    let s = symlink_added();
    let oid = s.repo.git(&["rev-parse", "HEAD:link"]).trim().to_owned();
    let object = s
        .repo
        .path()
        .join(".git/objects")
        .join(&oid[..2])
        .join(&oid[2..]);
    let bytes = std::fs::read(&object).expect("a loose object");
    let mut perms = std::fs::metadata(&object).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
    std::fs::set_permissions(&object, perms).unwrap();
    let mut damaged = bytes.clone();
    let n = damaged.len();
    damaged[n - 8..].fill(0xff);
    std::fs::write(&object, damaged).unwrap();

    let out = run(&cmd_args("raw", &s, &[]));
    assert_eq!(out.code, Some(2), "{}", out.stderr_text());
    assert!(
        out.stdout_text()
            .contains("# not analyzed: symlink, plain diff unavailable: "),
        "{}",
        out.stdout_text()
    );
    assert!(
        out.stderr_text()
            .contains("error: raw: 1 file(s) could not be shown in full"),
        "{}",
        out.stderr_text()
    );
    // The other commands that do not print the file still pass.
    let control = run(&cmd_args("raw", &symlink_added(), &[]));
    assert_eq!(control.code, Some(0), "{}", control.stderr_text());
}

/// A run that cannot do its job never reports success: a path that is not
/// readable, a path that is a file, a revision that is not there, and a
/// command line that means nothing each give a nonzero code and no stdout.
#[test]
fn an_unknown_or_failed_run_never_exits_0() {
    let s = rename_edit();
    let file = s.repo.path().join("b2.txt");
    let file = file.to_str().expect("UTF-8");
    let cases: Vec<Vec<OsString>> = vec![
        os(&[
            "model",
            "--repo",
            "/no/such/dir",
            "--base",
            "a",
            "--head",
            "b",
        ]),
        os(&["raw", "--repo", file, "--base", "a", "--head", "b"]),
        os(&["check", "--repo", file, "--base", "a", "--head", "b"]),
        cmd_args("model", &s, &["--rules", "missing"]),
        os(&[
            "model",
            "--repo",
            &path_of(&s),
            "--base",
            "missing",
            "--head",
            &s.head,
        ]),
        os(&["whatever"]),
        os(&["model", "--unknown"]),
        vec![],
    ];
    for args in cases {
        let out = run(&args);
        assert!(
            matches!(out.code, Some(c) if c != 0),
            "{args:?} exited {:?}",
            out.code
        );
        assert!(out.stdout.is_empty(), "{args:?}: stdout {:?}", out.stdout);
        assert!(!out.stderr.is_empty(), "{args:?}: no message");
    }
}

// ---- schema (ADR 0028, R93) ----

/// The directory that the schema tests run in: not a repository.
const NOT_A_REPOSITORY: &str = "/";

#[test]
fn schema_prints_a_draft_2020_12_schema_with_one_newline_for_both_names() {
    let from_tool = run_in(TOOL, Some(Path::new(NOT_A_REPOSITORY)), &os(&["schema"]));
    let from_rvt = run_in(RVT, Some(Path::new(NOT_A_REPOSITORY)), &os(&["schema"]));
    for (name, out) in [("review-tool", &from_tool), ("rvt", &from_rvt)] {
        assert_eq!(out.code, Some(0), "{name}: {}", out.stderr_text());
        assert!(out.stderr.is_empty(), "{name}: stderr {:?}", out.stderr);
        assert!(out.stdout.ends_with(b"}\n"), "{name}");
        assert!(!out.stdout.ends_with(b"\n\n"), "{name}");
        let schema: serde_json::Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            schema["$schema"], "https://json-schema.org/draft/2020-12/schema",
            "{name}"
        );
        assert_terminal_safe(name, &out.stdout);
    }
    assert_eq!(from_tool.stdout, from_rvt.stdout);
}

/// I5: the same bytes from two processes. Each process seeds its hash maps
/// differently, so an iteration order that reached the schema would show here.
#[test]
fn the_schema_is_identical_across_two_processes() {
    let first = run_in(TOOL, Some(Path::new(NOT_A_REPOSITORY)), &os(&["schema"]));
    let second = run_in(TOOL, Some(Path::new(NOT_A_REPOSITORY)), &os(&["schema"]));
    assert_eq!(first.code, Some(0), "{}", first.stderr_text());
    assert!(!first.stdout.is_empty());
    assert_eq!(first.stdout, second.stdout, "two runs differ");
}

/// The schema names the version the model prints: a bump of `SCHEMA_VERSION`
/// changes both, and the model snapshots say 2.
#[test]
fn the_schema_pins_the_version_that_the_model_prints() {
    let schema = run(&os(&["schema"]));
    let schema: serde_json::Value = serde_json::from_slice(&schema.stdout).expect("JSON");
    let model = run(&cmd_args("model", &rename_edit(), &[]));
    let model: serde_json::Value = serde_json::from_slice(&model.stdout).expect("JSON");
    assert_eq!(
        schema["properties"]["schema_version"]["const"],
        model["schema_version"]
    );
    assert_eq!(model["schema_version"], 2);
}

/// The printed schema is a reviewed diff: a change to a model type, to a doc
/// comment (they are the `description`s), or to schemars or its features shows
/// here. The text has no path and no platform name.
#[test]
fn schema_snapshot() {
    let out = run(&os(&["schema"]));
    assert_eq!(out.code, Some(0), "{}", out.stderr_text());
    insta::assert_snapshot!("schema", out.stdout_text());
}

#[test]
fn schema_takes_no_arguments() {
    // The bare command works, so each refusal below is about the argument.
    assert_eq!(run(&os(&["schema"])).code, Some(0));
    for args in [
        os(&["schema", "extra"]),
        os(&["schema", "--repo", "."]),
        os(&["schema", "--base", "a", "--head", "b"]),
        os(&["schema", "--rules", "a"]),
        os(&["schema", "--unknown"]),
    ] {
        assert_usage_error(&format!("{args:?}"), &args);
    }
}

/// `schema` reads no stdin: it finishes while a pipe to its stdin stays open
/// and empty. A run that waited for input would be killed after ten seconds.
#[test]
#[allow(clippy::disallowed_methods)]
fn schema_does_not_read_stdin() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let mut child = Command::new(TOOL)
        .env_clear()
        .arg("schema")
        .current_dir(NOT_A_REPOSITORY)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("cannot run the binary");
    // `child.stdin` stays open until the end of the test.
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("cannot wait") {
            break status;
        }
        if Instant::now() > deadline {
            child
                .kill()
                .expect("cannot stop the child that this test started");
            child.wait().expect("cannot wait");
            panic!("schema waited for stdin");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(0));
    drop(child.stdin.take());
}

#[test]
fn schema_help_has_the_exit_codes_and_the_top_level_help_lists_it() {
    for flag in ["--help", "-h"] {
        let out = run(&os(&["schema", flag]));
        assert_eq!(out.code, Some(0), "schema {flag}");
        assert!(out.stderr.is_empty());
        let help = out.stdout_text();
        for line in ["Exit codes:", "0  success", "2  usage or environment error"] {
            assert!(help.contains(line), "schema {flag}: no {line:?} in {help}");
        }
        // `schema` checks nothing and resolves no revision: it cannot exit 1.
        for line in ["1  conservation failure", "merge base", "250,000"] {
            assert!(!help.contains(line), "schema {flag}: {line:?} in {help}");
        }
        assert!(!help.contains("--base"), "schema {flag}: {help}");
        let top = run(&os(&[flag]));
        assert!(
            top.stdout_text().contains("schema"),
            "{}",
            top.stdout_text()
        );
    }
}
