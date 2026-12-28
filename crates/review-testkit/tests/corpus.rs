//! The local corpus runner (ADR 0029), on synthetic manifests and fixture
//! repositories built in temp dirs. Nothing here reads `~/.config`: every run of
//! the binary starts from an empty environment, and `HOME` is set only to a temp
//! dir.
//!
//! The positive control that shows the poisoned fixture's trap can fire is in
//! `review-core/tests/never_execute.rs`. Without it, an absent sentinel here
//! would prove nothing.

// This file runs our own `corpus` binary and its own test binary.
#![allow(clippy::disallowed_methods)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use review_core::{Options, build_model};
use review_testkit::corpus::{
    self, Change, Failure, MAX_CHANGES, MAX_MANIFEST_BYTES, ManifestError, check_change,
    load_manifest, parse_manifest, run_changes, verifier_code, verify_model,
};
use review_testkit::{Scenario, cohorts, poisoned, poisoned_paths, rename_edit, unrelated};

const BIN: &str = env!("CARGO_BIN_EXE_corpus");

// ---- helpers ----

/// A TOML basic string. `{:?}` would write `\0` and `\u{7}`, which TOML rejects.
fn q(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One `[[change]]` table with every key.
fn table(label: &str, repo: &str, base: &str, head: &str) -> String {
    format!(
        "[[change]]\nlabel = {}\nrepo = {}\nbase = {}\nhead = {}\nshape = \"single change\"\nlate_find = false\n\n",
        q(label),
        q(repo),
        q(base),
        q(head)
    )
}

/// A table for a fixture repository, at its base and head.
fn table_for(label: &str, s: &Scenario) -> String {
    table(label, s.repo.path().to_str().unwrap(), &s.base, &s.head)
}

fn valid() -> String {
    table("C1", "/srv/example", "main", "feature/x")
}

fn refused(text: &str) -> &'static str {
    match parse_manifest(text) {
        Ok(_) => panic!("accepted: {text}"),
        Err(e) => e.class(),
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
}

/// Runs the binary with an empty environment plus `env`, and asserts that it
/// printed nothing on stderr.
fn run_bin(args: &[&OsStr], cwd: &Path, env: &[(&str, &OsStr)]) -> Run {
    let out = Command::new(BIN)
        .env_clear()
        .envs(env.iter().copied())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("cannot run the binary");
    assert!(
        out.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Run {
        code: out.status.code(),
        stdout: String::from_utf8(out.stdout).expect("stdout is not UTF-8"),
    }
}

/// Runs the binary on the manifest at `path`, in a fresh empty cwd.
fn run_on(path: &Path) -> Run {
    let cwd = tempfile::tempdir().unwrap();
    let run = run_bin(&[path.as_os_str()], cwd.path(), &[]);
    assert_eq!(
        fs::read_dir(cwd.path()).unwrap().count(),
        0,
        "the run wrote a file in its cwd"
    );
    run
}

fn write_manifest(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("corpus.toml");
    fs::write(&path, text).unwrap();
    path
}

/// `[a-z][a-z0-9_]{0,39}`: what a failure code looks like.
fn is_code(s: &str) -> bool {
    let mut chars = s.chars();
    s.len() <= 40
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `C` and 1 to 15 ASCII digits.
fn is_label(s: &str) -> bool {
    s.strip_prefix('C')
        .is_some_and(|d| (1..=15).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit()))
}

/// The whole stdout of a run that reached the changes: one line per label, in
/// order, then one of the two last lines. It returns the last line. A line of
/// any other shape, or a digit outside a label, fails. This is what keeps a
/// path, a revision, a count or a time out of the output.
fn assert_grammar(stdout: &str, labels: &[&str]) -> String {
    assert!(stdout.ends_with('\n'), "no final newline: {stdout:?}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), labels.len() + 1, "{stdout:?}");
    for (line, label) in lines.iter().zip(labels) {
        assert!(is_label(label));
        let rest = line
            .strip_prefix(label)
            .and_then(|r| r.strip_prefix(": "))
            .unwrap_or_else(|| panic!("line {line:?} is not for {label}"));
        let ok = rest == "ok" || rest.strip_prefix("FAILED ").is_some_and(is_code);
        assert!(ok, "bad line {line:?}");
    }
    let last = lines[labels.len()];
    assert!(
        last == "corpus: every change passed" || last == "corpus: some change failed",
        "bad last line {last:?}"
    );
    // The only digits are in the labels.
    let digits_outside: String = lines
        .iter()
        .zip(labels)
        .map(|(l, label)| l[label.len()..].to_owned())
        .chain([last.to_owned()])
        .collect();
    assert!(
        !digits_outside.bytes().any(|b| b.is_ascii_digit()),
        "a digit outside a label: {stdout:?}"
    );
    last.to_owned()
}

/// The whole stdout of a manifest error: one line, a fixed class.
fn assert_manifest_error(run: &Run, class: &str) {
    assert_eq!(run.code, Some(2), "{:?}", run.stdout);
    assert_eq!(
        run.stdout,
        format!("corpus: manifest error ({class})\n"),
        "{:?}",
        run.stdout
    );
}

/// No part of the repository path (the whole path, or any component of four
/// bytes or more, which includes the random temp name) and none of `secrets`
/// is in the output.
fn assert_no_leak(stdout: &str, repo: &Path, secrets: &[&str]) {
    assert!(
        !stdout.contains(repo.to_str().unwrap()),
        "the path is in the output: {stdout:?}"
    );
    for part in repo.components() {
        if let Component::Normal(name) = part {
            let name = name.to_str().unwrap();
            if name.len() >= 4 {
                assert!(!stdout.contains(name), "{name:?} is in {stdout:?}");
            }
        }
    }
    for secret in secrets {
        assert!(!stdout.contains(secret), "{secret:?} is in {stdout:?}");
    }
}

/// Names and sizes under `dir`, sorted, to compare before and after a run.
fn listing(dir: &Path) -> Vec<(String, u64)> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, u64)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            let rel = entry
                .path()
                .strip_prefix(base)
                .unwrap()
                .display()
                .to_string();
            out.push((rel, meta.len()));
            if meta.is_dir() {
                walk(&entry.path(), base, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

// ---- the manifest parser ----

#[test]
fn a_valid_manifest_parses_with_every_field() {
    let text = format!(
        "{}{}",
        table("C1", "/srv/example-service", "main", "feature/add-widget"),
        "[[change]]\nlabel = \"C20\"\nrepo = \"/srv/example-library\"\nbase = \"release/1.x\"\nhead = \"agent/refactor\"\nshape = \"stacked change\"\nlate_find = true\n"
    );
    let changes = parse_manifest(&text).expect("a valid manifest");
    assert_eq!(
        changes,
        [
            Change {
                label: "C1".into(),
                repo: PathBuf::from("/srv/example-service"),
                base: "main".into(),
                head: "feature/add-widget".into(),
                shape: "single change".into(),
                late_find: false,
            },
            Change {
                label: "C20".into(),
                repo: PathBuf::from("/srv/example-library"),
                base: "release/1.x".into(),
                head: "agent/refactor".into(),
                shape: "stacked change".into(),
                late_find: true,
            },
        ]
    );
}

#[test]
fn a_late_find_that_is_a_short_text_is_accepted_and_is_not_marked() {
    // An older manifest keeps a short text in `late_find`. The runner never reads
    // the key, so the text is checked for size and control characters and is not
    // kept: the change reads as not marked.
    for note in ["no", "", "found late in review", &"x".repeat(200)] {
        let text = valid().replace("late_find = false", &format!("late_find = {note:?}"));
        assert_ne!(text, valid());
        let changes = parse_manifest(&text).unwrap_or_else(|e| panic!("{note:?}: {}", e.class()));
        assert_eq!(changes.len(), 1);
        assert!(!changes[0].late_find, "{note:?}");
    }
}

#[test]
fn a_late_find_text_over_200_bytes_or_with_a_control_character_is_refused() {
    // Each entry is the TOML text of a string, with the escapes of TOML.
    let long = format!("\"{}\"", "x".repeat(201));
    for note in [
        long.as_str(),
        "\"a\\u0007b\"",
        "\"a\\u007fb\"",
        "\"a\\u0085b\"",
    ] {
        let text = valid().replace("late_find = false", &format!("late_find = {note}"));
        assert_ne!(text, valid());
        assert_eq!(refused(&text), "shape", "{note}");
    }
}

#[test]
fn the_example_manifest_follows_the_layout() {
    // Parsed only: no repository is opened, and the paths are invented.
    let example = include_str!("../../../corpus/manifest.example.toml");
    let changes = parse_manifest(example).expect("the example manifest");
    let labels: Vec<&str> = changes.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["C1", "C2"]);
}

#[test]
fn an_unknown_key_is_refused() {
    let in_table = format!("{}extra = 1\n", valid());
    assert_eq!(refused(&in_table), "invalid");
    let top_level = format!("version = 1\n{}", valid());
    assert_eq!(refused(&top_level), "invalid");
    // A differently spelled table is an unknown top-level key too.
    assert_eq!(
        refused(&valid().replace("[[change]]", "[[changes]]")),
        "invalid"
    );
}

#[test]
fn a_missing_key_is_refused() {
    for key in ["label", "repo", "base", "head", "shape", "late_find"] {
        let text: String = valid()
            .lines()
            .filter(|l| !l.starts_with(&format!("{key} =")))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_ne!(text, valid(), "{key} was not removed");
        assert_eq!(refused(&text), "invalid", "{key}");
    }
}

#[test]
fn a_wrong_type_is_refused() {
    for (from, to) in [
        ("late_find = false", "late_find = 0"),
        ("late_find = false", "late_find = [true]"),
        ("label = \"C1\"", "label = 1"),
        ("base = \"main\"", "base = 5"),
        ("shape = \"single change\"", "shape = [\"a\"]"),
        ("repo = \"/srv/example\"", "repo = true"),
    ] {
        let text = valid().replace(from, to);
        assert_ne!(text, valid());
        assert_eq!(refused(&text), "invalid", "{to}");
    }
    // `change` as one table and not an array of tables.
    assert_eq!(
        refused(&valid().replace("[[change]]", "[change]")),
        "invalid"
    );
}

#[test]
fn text_that_is_not_toml_is_refused() {
    assert_eq!(refused("[[change"), "invalid");
    assert_eq!(refused("not toml at all"), "invalid");
}

#[test]
fn a_manifest_with_no_change_is_refused() {
    assert_eq!(refused(""), "no_changes");
    assert_eq!(refused("# only a comment\n"), "no_changes");
    assert_eq!(refused("change = []\n"), "no_changes");
}

#[test]
fn a_bad_label_is_refused() {
    let too_long = format!("C{}", "1".repeat(16));
    for label in [
        "c1",
        "C",
        "C1x",
        "x1",
        "1",
        "",
        " C1",
        "C1 ",
        "C-1",
        "C+1",
        "C1\n",
        "C\u{0661}", // an Arabic-Indic digit
        "C\u{ff11}", // a full-width digit
        &too_long,
    ] {
        let text = valid().replace("label = \"C1\"", &format!("label = {}", q(label)));
        assert_eq!(refused(&text), "label", "{label:?}");
    }
    // The longest label that fits, and a leading zero.
    for label in [
        format!("C{}", "1".repeat(15)),
        "C01".to_owned(),
        "C0".to_owned(),
    ] {
        let text = valid().replace("label = \"C1\"", &format!("label = {}", q(&label)));
        parse_manifest(&text).unwrap_or_else(|e| panic!("{label}: {}", e.class()));
    }
}

#[test]
fn a_duplicate_label_is_refused() {
    let text = format!("{}{}", valid(), table("C1", "/srv/other", "a", "b"));
    assert_eq!(refused(&text), "duplicate_label");
    // `C1` and `C01` are two labels.
    let text = format!("{}{}", valid(), table("C01", "/srv/other", "a", "b"));
    parse_manifest(&text).expect("C1 and C01 differ");
}

#[test]
fn a_repo_that_is_not_an_absolute_path_is_refused() {
    let nul = "/srv/a\u{0}b".to_owned();
    let long = format!("/{}", "a".repeat(corpus::MAX_REPO_BYTES));
    for repo in [
        "relative/path",
        "./here",
        "../up",
        "~",
        "~/work/repo",
        "~user/repo",
        "",
        &nul,
        &long,
    ] {
        let text = valid().replace("repo = \"/srv/example\"", &format!("repo = {}", q(repo)));
        assert_eq!(refused(&text), "repo", "{repo:?}");
    }
    // The longest that fits.
    let longest = format!("/{}", "a".repeat(corpus::MAX_REPO_BYTES - 1));
    let text = valid().replace(
        "repo = \"/srv/example\"",
        &format!("repo = {}", q(&longest)),
    );
    parse_manifest(&text).expect("the longest path");
}

#[test]
fn an_empty_or_long_revision_is_refused() {
    let long = "r".repeat(corpus::MAX_REVISION_BYTES + 1);
    for key in ["base", "head"] {
        let was = if key == "base" { "main" } else { "feature/x" };
        for value in ["", &long] {
            let text = valid().replace(
                &format!("{key} = \"{was}\""),
                &format!("{key} = {}", q(value)),
            );
            assert_eq!(
                refused(&text),
                "base_or_head",
                "{key} {} bytes",
                value.len()
            );
        }
        let fits = "r".repeat(corpus::MAX_REVISION_BYTES);
        let text = valid().replace(
            &format!("{key} = \"{was}\""),
            &format!("{key} = {}", q(&fits)),
        );
        parse_manifest(&text).expect("the longest revision");
    }
}

#[test]
fn a_bad_shape_is_refused() {
    let was = "shape = \"single change\"";
    let long = "s".repeat(corpus::MAX_SHAPE_BYTES + 1);
    for shape in [
        long.as_str(),
        "two\nlines",
        "tab\there",
        "bell\u{7}",
        "del\u{7f}",
        "c1\u{85}",
        "esc\u{1b}[31m",
    ] {
        let text = valid().replace(was, &format!("shape = {}", q(shape)));
        assert_eq!(refused(&text), "shape", "{shape:?}");
    }
    // 200 bytes fit, and so do non-ASCII letters and an empty shape.
    for shape in [
        "s".repeat(corpus::MAX_SHAPE_BYTES),
        "caf\u{e9}".into(),
        String::new(),
    ] {
        let text = valid().replace(was, &format!("shape = {}", q(&shape)));
        parse_manifest(&text).expect("a fitting shape");
    }
}

#[test]
fn a_file_over_1_mib_is_refused_and_one_of_exactly_1_mib_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut text = valid();
    let pad = usize::try_from(MAX_MANIFEST_BYTES).unwrap() - text.len() - 1;
    text.push('#');
    text.push_str(&"x".repeat(pad));
    assert_eq!(text.len() as u64, MAX_MANIFEST_BYTES);
    let path = write_manifest(dir.path(), &text);
    assert_eq!(load_manifest(&path).expect("exactly 1 MiB").len(), 1);

    text.push('x');
    let path = write_manifest(dir.path(), &text);
    assert_eq!(load_manifest(&path).unwrap_err().class(), "too_large");
}

#[test]
fn more_than_1000_tables_are_refused_and_1000_are_read() {
    let tables = |n: usize| -> String {
        (1..=n)
            .map(|i| table(&format!("C{i}"), "/srv/example", "main", "feature/x"))
            .collect()
    };
    assert_eq!(
        parse_manifest(&tables(MAX_CHANGES)).unwrap().len(),
        MAX_CHANGES
    );
    assert_eq!(refused(&tables(MAX_CHANGES + 1)), "too_many");
}

#[test]
fn a_manifest_that_is_not_utf8_or_not_a_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bytes.toml");
    fs::write(&path, [0xff, 0xfe, 0x00, b'[', b'[']).unwrap();
    assert_eq!(load_manifest(&path).unwrap_err().class(), "not_utf8");
    assert_eq!(load_manifest(dir.path()).unwrap_err().class(), "unreadable");
    // A device is not a regular file. `/dev/null` reads as an empty file, so a
    // check that only read it would call it "no_changes".
    assert_eq!(
        load_manifest(Path::new("/dev/null")).unwrap_err().class(),
        "unreadable"
    );
    assert_eq!(
        load_manifest(&dir.path().join("missing.toml"))
            .unwrap_err()
            .class(),
        "unreadable"
    );
}

#[test]
fn deeply_nested_input_is_refused_and_does_not_overflow_the_stack() {
    let dir = tempfile::tempdir().unwrap();
    let max = usize::try_from(MAX_MANIFEST_BYTES).unwrap();
    for text in [
        format!("x = {}", "[".repeat(max - 8)),
        format!("x = {}", "{a=".repeat(max / 4)),
        "[[a]]\n".repeat(max / 6 - 1),
    ] {
        let path = write_manifest(dir.path(), &text);
        let err = load_manifest(&path).unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid | ManifestError::TooMany),
            "{}",
            err.class()
        );
    }
}

#[test]
fn a_balanced_deep_value_in_late_find_is_refused_without_overflowing_a_2_mib_stack() {
    // `late_find` takes a bool or a text, and serde buffers an untagged value
    // before it chooses: a deep array there must not recurse without a limit.
    for depth in [200, 5_000, 100_000, 400_000] {
        let value = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        let text = valid().replace("late_find = false", &format!("late_find = {value}"));
        let outcome = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || parse_manifest(&text).map_err(|e| e.class()))
            .unwrap()
            .join()
            .expect("the parser must not overflow its stack");
        assert_eq!(outcome, Err("invalid"), "depth {depth}");
    }
}

// ---- the failure codes ----

#[test]
fn a_verifier_code_is_the_first_word_and_nothing_else() {
    assert_eq!(
        verifier_code("graph_cohort (hunk 3 of /secret/path)"),
        "graph_cohort"
    );
    assert_eq!(verifier_code("recompute"), "recompute");
    assert_eq!(
        verifier_code("hunk_count (file a.py: 3 != 4)"),
        "hunk_count"
    );
    // Anything that is not a code gets one fixed word.
    for odd in [
        "",
        " leading (x)",
        "Upper (x)",
        "/secret/path (x)",
        "9lives (x)",
        "has-dash (x)",
        &format!("{} (x)", "a".repeat(41)),
    ] {
        assert_eq!(verifier_code(odd), "conservation", "{odd:?}");
    }
}

/// Records the order of writes and flushes, so a test can see that each line is
/// flushed as it is written (the owner sees progress on a long run).
#[derive(Default)]
struct Journal(Vec<&'static str>);

impl std::io::Write for Journal {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.push("write");
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.push("flush");
        Ok(())
    }
}

#[test]
fn every_line_is_flushed_as_it_is_written() {
    let table = |l: &str| Change {
        label: l.into(),
        repo: PathBuf::from("/srv/example"),
        base: "main".into(),
        head: "topic".into(),
        shape: "single change".into(),
        late_find: false,
    };
    let changes = [table("C1"), table("C2")];
    let mut journal = Journal::default();
    let passed = run_changes(&changes, &|_| Ok(()), &mut journal).expect("writes");
    assert!(passed);
    // A flush follows the last write of each change line, before the next change
    // is checked: at least one flush for each of the two lines, and the first
    // flush comes before the second line is written.
    let flushes = journal.0.iter().filter(|s| **s == "flush").count();
    assert!(flushes >= 3, "{:?}", journal.0);
    let first_flush = journal.0.iter().position(|s| *s == "flush").unwrap();
    let writes_before = journal.0[..first_flush]
        .iter()
        .filter(|s| **s == "write")
        .count();
    assert!(
        (1..=2).contains(&writes_before),
        "the first line is not flushed before the second is written: {:?}",
        journal.0
    );
}

#[test]
fn a_real_conservation_failure_gives_the_verifiers_code() {
    let s = rename_edit();
    let opts = Options::default();
    let mut model = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
    verify_model(s.repo.path(), &model, &opts).expect("the real model verifies");
    model.hunks.pop().expect("the fixture has a hunk");
    let Err(Failure::Verifier(code)) = verify_model(s.repo.path(), &model, &opts) else {
        panic!("a tampered model passed or failed in another way");
    };
    assert!(is_code(&code), "{code:?}");
    assert_ne!(code, "conservation", "the code was not read");
}

// ---- the runner, in process ----

fn changes(labels: &[&str]) -> Vec<Change> {
    labels
        .iter()
        .map(|l| Change {
            label: (*l).into(),
            repo: PathBuf::from("/srv/example"),
            base: "main".into(),
            head: "feature/x".into(),
            shape: "single change".into(),
            late_find: false,
        })
        .collect()
}

fn run_with(labels: &[&str], check: corpus::Check<'_>) -> (bool, String) {
    let mut out = Vec::new();
    let all = run_changes(&changes(labels), check, &mut out).unwrap();
    (all, String::from_utf8(out).unwrap())
}

#[test]
fn a_verifier_failure_prints_its_code_and_the_run_goes_on() {
    let (all, out) = run_with(&["C1", "C2", "C3"], &|c| {
        if c.label == "C2" {
            Err(Failure::Verifier("graph_cohort".into()))
        } else {
            Ok(())
        }
    });
    assert!(!all);
    assert_eq!(
        out,
        "C1: ok\nC2: FAILED graph_cohort\nC3: ok\ncorpus: some change failed\n"
    );
}

#[test]
fn a_panic_in_one_change_is_reported_and_the_run_goes_on() {
    let (all, out) = run_with(&["C1", "C2", "C3"], &|c| {
        if c.label == "C2" {
            panic!("secret text from a repository: /private/path abc123");
        }
        Ok(())
    });
    assert!(!all);
    assert_eq!(
        out,
        "C1: ok\nC2: FAILED panic\nC3: ok\ncorpus: some change failed\n"
    );
    // A panic that carries a value that is not text.
    let (all, out) = run_with(&["C1"], &|_| std::panic::panic_any(7_u32));
    assert!(!all);
    assert_eq!(out, "C1: FAILED panic\ncorpus: some change failed\n");
}

#[test]
fn a_verifier_code_that_is_not_a_code_is_never_printed() {
    for bad in [
        "/secret/path",
        "has space",
        "UPPER",
        "",
        "9x",
        "a\nb",
        &"a".repeat(41),
    ] {
        let (all, out) = run_with(&["C1"], &|_| Err(Failure::Verifier(bad.to_owned())));
        assert!(!all);
        assert_eq!(
            out, "C1: FAILED conservation\ncorpus: some change failed\n",
            "{bad:?}"
        );
    }
}

#[test]
fn every_failure_has_a_short_fixed_code() {
    for f in [
        Failure::Open,
        Failure::Revision,
        Failure::Build,
        Failure::Panic,
    ] {
        assert!(is_code(f.code()), "{f:?}");
    }
    assert_eq!(Failure::Open.code(), "open");
    assert_eq!(Failure::Revision.code(), "revision");
    assert_eq!(Failure::Build.code(), "build");
    assert_eq!(Failure::Panic.code(), "panic");
}

#[test]
fn every_manifest_error_has_a_lower_case_class() {
    let all = [
        ManifestError::HomeNotSet,
        ManifestError::Usage,
        ManifestError::Unreadable,
        ManifestError::TooLarge,
        ManifestError::NotUtf8,
        ManifestError::Invalid,
        ManifestError::NoChanges,
        ManifestError::TooMany,
        ManifestError::Label,
        ManifestError::DuplicateLabel,
        ManifestError::Repo,
        ManifestError::BaseOrHead,
        ManifestError::Shape,
    ];
    let classes: Vec<&str> = all.iter().map(|e| e.class()).collect();
    for c in &classes {
        assert!(is_code(c), "{c}");
    }
    let mut sorted = classes.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        all.len(),
        "two errors share a class: {classes:?}"
    );
}

#[test]
fn the_check_of_a_change_names_a_missing_repository_and_a_missing_revision() {
    let s = rename_edit();
    let mut c = changes(&["C1"]).remove(0);
    c.repo = s.repo.path().to_path_buf();
    c.base = s.base.clone();
    c.head = s.head.clone();
    assert_eq!(check_change(&c), Ok(()));
    c.head = "no-such-branch".into();
    assert_eq!(check_change(&c), Err(Failure::Revision));
    c.head = s.head.clone();
    c.repo = s.repo.path().join("not-there");
    assert_eq!(check_change(&c), Err(Failure::Open));
}

// ---- the binary ----

#[test]
fn two_fixture_repositories_pass() {
    let (a, b) = (rename_edit(), cohorts());
    let dir = tempfile::tempdir().unwrap();
    let text = format!("{}{}", table_for("C1", &a), table_for("C2", &b));
    let path = write_manifest(dir.path(), &text);
    let run = run_on(&path);
    assert_eq!(run.code, Some(0), "{:?}", run.stdout);
    assert_eq!(run.stdout, "C1: ok\nC2: ok\ncorpus: every change passed\n");
    assert_eq!(
        assert_grammar(&run.stdout, &["C1", "C2"]),
        "corpus: every change passed"
    );
    // The same bytes on a second run.
    assert_eq!(run_on(&path).stdout, run.stdout);
}

#[test]
fn a_missing_head_revision_fails_that_change_only_and_prints_neither_it_nor_the_path() {
    let (a, b) = (rename_edit(), cohorts());
    let dir = tempfile::tempdir().unwrap();
    let missing = "no-such-branch-zq81";
    let text = format!(
        "{}{}",
        table_for("C1", &a),
        table("C2", b.repo.path().to_str().unwrap(), &b.base, missing)
    );
    let run = run_on(&write_manifest(dir.path(), &text));
    assert_eq!(run.code, Some(1), "{:?}", run.stdout);
    assert_eq!(
        run.stdout,
        "C1: ok\nC2: FAILED revision\ncorpus: some change failed\n"
    );
    assert_grammar(&run.stdout, &["C1", "C2"]);
    assert_no_leak(
        &run.stdout,
        b.repo.path(),
        &[missing, a.base.as_str(), a.head.as_str(), b.base.as_str()],
    );
}

#[test]
fn unrelated_histories_a_missing_repository_and_a_directory_that_is_no_repository_fail_with_a_category()
 {
    let u = unrelated();
    let ok = rename_edit();
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("empty-dir");
    fs::create_dir(&empty).unwrap();
    let gone = dir.path().join("gone-repo-zq81");
    let text = format!(
        "{}{}{}{}",
        table_for("C1", &u),
        table("C2", gone.to_str().unwrap(), "main", "feature"),
        table("C3", empty.to_str().unwrap(), "main", "feature"),
        table_for("C4", &ok),
    );
    let run = run_on(&write_manifest(dir.path(), &text));
    assert_eq!(run.code, Some(1), "{:?}", run.stdout);
    assert_eq!(
        run.stdout,
        "C1: FAILED revision\nC2: FAILED open\nC3: FAILED open\nC4: ok\ncorpus: some change failed\n"
    );
    assert_grammar(&run.stdout, &["C1", "C2", "C3", "C4"]);
    assert_no_leak(&run.stdout, dir.path(), &["gone-repo-zq81", "empty-dir"]);
    assert_no_leak(&run.stdout, u.repo.path(), &[]);
}

#[test]
fn the_poisoned_fixture_runs_nothing_and_is_reported_without_a_message() {
    let s = poisoned();
    let p = poisoned_paths(&s);
    assert!(!p.sentinel.exists(), "the sentinel exists before the run");
    let dir = tempfile::tempdir().unwrap();
    let text = table_for("C1", &s);
    let path = write_manifest(dir.path(), &text);
    let run = run_on(&path);
    assert!(
        !p.sentinel.exists(),
        "the payload ran: the corpus runner executed repo-controlled code"
    );
    assert_eq!(run.code, Some(0), "{:?}", run.stdout);
    assert_eq!(run.stdout, "C1: ok\ncorpus: every change passed\n");
    assert_no_leak(
        &run.stdout,
        s.repo.path(),
        &[s.base.as_str(), s.head.as_str()],
    );
    assert_no_leak(&run.stdout, &p.root, &[]);
    // From inside the repository too: a run that read the work tree or the
    // current directory would find the hooks.
    let cwd_run = run_bin(&[path.as_os_str()], s.repo.path(), &[]);
    assert_eq!(cwd_run.stdout, run.stdout);
    assert!(!p.sentinel.exists(), "the payload ran from the work tree");
}

#[test]
fn a_symlinked_repo_path_is_followed() {
    let s = rename_edit();
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("link-to-repo-zq81");
    std::os::unix::fs::symlink(s.repo.path(), &link).unwrap();
    let text = table("C1", link.to_str().unwrap(), &s.base, &s.head);
    let run = run_on(&write_manifest(dir.path(), &text));
    assert_eq!(run.stdout, "C1: ok\ncorpus: every change passed\n");
    assert_eq!(run.code, Some(0));
}

#[test]
fn a_manifest_error_stops_before_any_repository_is_opened_and_prints_one_fixed_line() {
    let s = rename_edit();
    let dir = tempfile::tempdir().unwrap();
    let good = table_for("C1", &s);
    let cases: [(String, &str); 8] = [
        (
            format!("{good}{}extra = 1\n", table("C2", "/srv/x", "a", "b")),
            "invalid",
        ),
        (
            format!("{good}{}", table("C1", "/srv/x", "a", "b")),
            "duplicate_label",
        ),
        (
            format!("{good}{}", table("c2", "/srv/x", "a", "b")),
            "label",
        ),
        (
            format!("{good}{}", table("C2", "relative/x", "a", "b")),
            "repo",
        ),
        (format!("{good}{}", table("C2", "~/x", "a", "b")), "repo"),
        (
            format!("{good}{}", table("C2", "/srv/x", "", "b")),
            "base_or_head",
        ),
        (
            format!(
                "{good}{}",
                table("C2", &format!("/{}", "a".repeat(10_000)), "a", "b")
            ),
            "repo",
        ),
        (format!("{good}[[change]]\nlabel = \"C2\"\n"), "invalid"),
    ];
    for (text, class) in &cases {
        let path = write_manifest(dir.path(), text);
        let run = run_on(&path);
        assert_manifest_error(&run, class);
        assert_no_leak(
            &run.stdout,
            s.repo.path(),
            &[s.base.as_str(), s.head.as_str(), "srv"],
        );
    }
}

#[test]
fn a_1_gib_sparse_file_is_refused_by_size_before_it_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("huge.toml");
    let file = fs::File::create(&path).unwrap();
    file.set_len(1 << 30).unwrap();
    drop(file);
    // The file is sparse: it must not take 1 GiB of disk.
    let on_disk = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&path).unwrap().blocks() * 512
    };
    assert!(
        on_disk < 1 << 20,
        "the test file is not sparse: {on_disk} bytes"
    );
    assert_eq!(load_manifest(&path).unwrap_err().class(), "too_large");
    assert_manifest_error(&run_on(&path), "too_large");
}

#[test]
fn a_hostile_manifest_is_refused_through_the_binary() {
    let dir = tempfile::tempdir().unwrap();
    let many: String = (1..=MAX_CHANGES + 1)
        .map(|i| table(&format!("C{i}"), "/srv/x", "main", "feat"))
        .collect();
    assert_manifest_error(&run_on(&write_manifest(dir.path(), &many)), "too_many");
    let long_repo = table("C1", &format!("/{}", "a".repeat(10_000)), "main", "feat");
    let run = run_on(&write_manifest(dir.path(), &long_repo));
    assert_manifest_error(&run, "repo");
    assert!(run.stdout.len() < 100);
    let nested = format!("x = {}", "[".repeat(1 << 19));
    assert_manifest_error(&run_on(&write_manifest(dir.path(), &nested)), "invalid");
}

#[test]
fn the_default_path_is_under_home_and_a_missing_home_is_refused() {
    let s = rename_edit();
    let home = tempfile::tempdir().unwrap();
    let cfg = home.path().join(".config/review-tool");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("corpus.toml"), table_for("C1", &s)).unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let run = run_bin(&[], cwd.path(), &[("HOME", home.path().as_os_str())]);
    assert_eq!(run.stdout, "C1: ok\ncorpus: every change passed\n");
    assert_eq!(run.code, Some(0));

    // No HOME and no argument: refused with one fixed line.
    assert_manifest_error(&run_bin(&[], cwd.path(), &[]), "home_not_set");
    assert_manifest_error(
        &run_bin(&[], cwd.path(), &[("HOME", OsStr::new(""))]),
        "home_not_set",
    );
    // An argument wins over HOME, and a missing HOME does not matter then.
    let path = write_manifest(cwd.path(), &table_for("C7", &s));
    let run = run_bin(&[path.as_os_str()], home.path(), &[]);
    assert_eq!(run.stdout, "C7: ok\ncorpus: every change passed\n");
    // Two arguments are a usage error.
    let two = [path.as_os_str(), path.as_os_str()];
    assert_manifest_error(&run_bin(&two, home.path(), &[]), "usage");
    // A HOME with no manifest in it.
    let empty = tempfile::tempdir().unwrap();
    assert_manifest_error(
        &run_bin(&[], cwd.path(), &[("HOME", empty.path().as_os_str())]),
        "unreadable",
    );
}

#[test]
fn a_run_writes_no_file_anywhere_it_can_see() {
    let s = rename_edit();
    let dir = tempfile::tempdir().unwrap();
    let path = write_manifest(dir.path(), &table_for("C1", &s));
    let cwd = tempfile::tempdir().unwrap();
    let (m0, r0) = (listing(dir.path()), listing(s.repo.path()));
    let run = run_bin(&[path.as_os_str()], cwd.path(), &[]);
    assert_eq!(run.code, Some(0));
    assert_eq!(listing(dir.path()), m0, "the manifest dir changed");
    assert_eq!(listing(s.repo.path()), r0, "the repository changed");
    assert!(listing(cwd.path()).is_empty(), "the cwd changed");
}

#[test]
fn the_runner_source_names_no_process_api() {
    for (name, src) in [
        ("src/corpus.rs", include_str!("../src/corpus.rs")),
        ("src/bin/corpus.rs", include_str!("../src/bin/corpus.rs")),
    ] {
        for word in [
            "process::Command",
            "Command::new",
            "std::process::{",
            "unsafe",
        ] {
            assert!(!src.contains(word), "{name} has {word:?}");
        }
        // The only std::process item allowed is the exit code of the binary.
        for (i, line) in src.lines().enumerate() {
            if line.contains("process::") {
                assert!(
                    line.contains("process::ExitCode"),
                    "{name}:{} uses {line:?}",
                    i + 1
                );
            }
        }
    }
}

// ---- a panic prints nothing on stderr ----

const CHILD_ENV: &str = "CORPUS_TEST_PANIC_CHILD";
const SECRET: &str = "SECRET-PANIC-TEXT-zq81";

/// Run twice. In the child (the env var is set) it calls `main_with`, as the
/// binary does, with a check that panics with a message. The parent starts the
/// child with `--nocapture`, so that the default panic hook would write to the
/// real stderr, and requires that stderr is empty and the output is the fixed
/// line.
#[test]
fn a_panic_message_never_reaches_stderr() {
    if let Some(manifest) = std::env::var_os(CHILD_ENV) {
        let code = corpus::main_with(
            &[manifest],
            None,
            &|c| {
                if c.label == "C2" {
                    panic!("{SECRET}");
                }
                Ok(())
            },
            &mut std::io::stdout().lock(),
        );
        assert_eq!(code, 1);
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let text = format!(
        "{}{}",
        table("C1", "/srv/x", "main", "feat"),
        table("C2", "/srv/y", "main", "feat")
    );
    let path = write_manifest(dir.path(), &text);
    let out = Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env(CHILD_ENV, &path)
        .args([
            "a_panic_message_never_reaches_stderr",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .output()
        .expect("cannot run the test binary");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "child failed: {stdout} {stderr}");
    assert!(
        stdout.contains("C1: ok\nC2: FAILED panic\ncorpus: some change failed\n"),
        "{stdout}"
    );
    assert!(
        !stderr.contains(SECRET),
        "the panic text is on stderr: {stderr}"
    );
    assert!(
        !stdout.contains(SECRET),
        "the panic text is on stdout: {stdout}"
    );
    assert!(
        !stderr.contains("panicked"),
        "the hook printed something: {stderr}"
    );
}
