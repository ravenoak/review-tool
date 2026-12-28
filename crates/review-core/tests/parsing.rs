//! Parse verdicts in the model (ADR 0022, R54 to R60): the three reasons
//! `unsupported_language`, `parse_error` and `parse_budget_exceeded`. Each is a
//! note: the file keeps its line hunks and stays listed (R59).
//!
//! The tests that count parses (which sides were parsed, and the work done) are
//! unit tests of the engine in `src/model/builder.rs`, because the counters are
//! crate-private.

use review_core::model::{Model, Reason};
use review_core::{Error, Options, build_model, check_conservation};
use review_testkit::{RepoBuilder, Scenario};

/// A repository whose base has `base` and whose head has `head`: `Some` writes a
/// file, `None` removes it.
fn scenario(base: &[(&str, &[u8])], head: &[(&str, Option<&[u8]>)]) -> Scenario {
    let mut repo = RepoBuilder::new();
    for (path, bytes) in base {
        repo.write(path, bytes);
    }
    let base = repo.commit("base");
    for (path, bytes) in head {
        match bytes {
            Some(bytes) => repo.write(path, bytes),
            None => repo.remove(path),
        }
    }
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

fn build(s: &Scenario, opts: &Options) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, opts)
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

fn file_index(m: &Model, path: &str) -> usize {
    m.files
        .iter()
        .position(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
        .unwrap_or_else(|| panic!("no file {path:?}"))
}

/// The reasons `not_analyzed` lists for a file, in the model's order.
fn reasons(m: &Model, path: &str) -> Vec<Reason> {
    let index = file_index(m, path);
    m.not_analyzed
        .iter()
        .filter(|n| n.file == index)
        .map(|n| n.reason)
        .collect()
}

/// How many of the file's hunks have lines.
fn line_hunks(m: &Model, path: &str) -> usize {
    let index = file_index(m, path);
    m.hunks
        .iter()
        .filter(|h| h.file == index && h.old_len + h.new_len > 0)
        .count()
}

/// A valid Python module of `n` small functions; `edit` changes one of them.
fn py(n: usize, edit: bool) -> Vec<u8> {
    (0..n)
        .map(|i| {
            let k = if edit && i == n / 2 { 1000 + i } else { i };
            format!("def f{i}(x):\n    return x + {k}\n\n")
        })
        .collect::<String>()
        .into_bytes()
}

/// The same for Rust.
fn rs(n: usize, edit: bool) -> Vec<u8> {
    (0..n)
        .map(|i| {
            let k = if edit && i == n / 2 { 1000 + i } else { i };
            format!("fn f{i}(x: u32) -> u32 {{\n    x + {k}\n}}\n\n")
        })
        .collect::<String>()
        .into_bytes()
}

/// `check_conservation` accepts the model: a parse reason hides nothing.
fn assert_checks(s: &Scenario, opts: &Options) {
    let m = build(s, opts);
    check_conservation(s.repo.path(), &m, opts).unwrap_or_else(|e| panic!("check: {e}"));
}

#[test]
fn go_file_is_unsupported_language_and_keeps_its_hunks() {
    let base: &[(&str, &[u8])] = &[
        ("cmd/main.go", b"package main\n\nfunc main() {}\n"),
        ("tests/helper.go", b"package tests\n\nvar A = 1\n"),
    ];
    let head: &[(&str, Option<&[u8]>)] = &[
        (
            "cmd/main.go",
            Some(b"package main\n\nfunc main() { run() }\n"),
        ),
        ("tests/helper.go", Some(b"package tests\n\nvar A = 2\n")),
    ];
    let s = scenario(base, head);
    let m = build(&s, &Options::default());
    for path in ["cmd/main.go", "tests/helper.go"] {
        assert_eq!(reasons(&m, path), [Reason::UnsupportedLanguage], "{path}");
        assert!(line_hunks(&m, path) > 0, "{path} keeps its line hunks");
    }
    assert_checks(&s, &Options::default());
}

/// R58: a file of kind `code` or `test` only. A config, a lockfile, prose and
/// governance file is classified by path and never unsupported.
#[test]
fn unsupported_language_is_for_code_and_test_only() {
    let names = [
        "data.json",
        "pyproject.toml",
        "README.md",
        "notes.txt",
        "Cargo.lock",
        "AGENTS.md",
        "docs/adr/0001-x.md",
        "Makefile",
        "tools/build.sh",
        "tests/helper.go",
    ];
    let base: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, &b"one\n"[..])).collect();
    let head: Vec<(&str, Option<&[u8]>)> =
        names.iter().map(|n| (*n, Some(&b"two\n"[..]))).collect();
    let s = scenario(&base, &head);
    let m = build(&s, &Options::default());
    for name in &names[..7] {
        assert_eq!(reasons(&m, name), [], "{name}");
    }
    for name in &names[7..] {
        assert_eq!(reasons(&m, name), [Reason::UnsupportedLanguage], "{name}");
    }
    assert_checks(&s, &Options::default());
}

#[test]
fn python_syntax_error_is_parse_error_and_keeps_its_hunks() {
    let base: &[(&str, &[u8])] = &[
        ("bad_new.py", b"def a():\n    return 1\n"),
        ("bad_old.py", b"def a(:\n    return 1\n"),
        ("bad.rs", b"fn a() {}\n"),
    ];
    let head: &[(&str, Option<&[u8]>)] = &[
        // The new side is the one that does not parse.
        (
            "bad_new.py",
            Some(b"def a():\n    return 1\ndef b(:\n    pass\n"),
        ),
        // The old side does not parse, and the new one does: still an error,
        // one reason for the file (R55).
        ("bad_old.py", Some(b"def a():\n    return 2\n")),
        ("bad.rs", Some(b"fn a() {}\nfn b( {\n")),
    ];
    let s = scenario(base, head);
    let m = build(&s, &Options::default());
    for path in ["bad_new.py", "bad_old.py", "bad.rs"] {
        assert_eq!(reasons(&m, path), [Reason::ParseError], "{path}");
        assert!(line_hunks(&m, path) > 0, "{path} keeps its line hunks");
    }
    assert_checks(&s, &Options::default());
}

#[test]
fn clean_python_and_rust_have_no_parse_reason() {
    let s = scenario(
        &[("ok.py", &py(20, false)), ("ok.rs", &rs(20, false))],
        &[
            ("ok.py", Some(&py(20, true))),
            ("ok.rs", Some(&rs(20, true))),
        ],
    );
    let m = build(&s, &Options::default());
    for path in ["ok.py", "ok.rs"] {
        assert_eq!(reasons(&m, path), [], "{path}");
        assert!(line_hunks(&m, path) > 0, "{path}");
    }
    assert!(m.not_analyzed.is_empty(), "{:?}", m.not_analyzed);
    assert_checks(&s, &Options::default());
}

/// The language comes from the new path (R57). The text `v0 = 0` is valid
/// Python and not valid Rust, so the verdict shows which grammar ran.
#[test]
fn a_rename_is_parsed_by_its_new_path_language() {
    let text: String = (0..30).map(|i| format!("v{i} = {i}\n")).collect();
    let edited = format!("{text}v30 = 30\n");
    let s = scenario(
        &[
            ("to_py.txt", text.as_bytes()),
            ("to_rs.txt", text.as_bytes()),
            ("to_go.py", text.as_bytes()),
            ("to_txt.py", text.as_bytes()),
        ],
        &[
            ("to_py.txt", None),
            ("to_rs.txt", None),
            ("to_go.py", None),
            ("to_txt.py", None),
            ("new_a.py", Some(edited.as_bytes())),
            ("new_b.rs", Some(edited.as_bytes())),
            ("new_c.go", Some(edited.as_bytes())),
            ("new_d.txt", Some(edited.as_bytes())),
        ],
    );
    let m = build(&s, &Options::default());
    for path in ["new_a.py", "new_b.rs", "new_c.go", "new_d.txt"] {
        let f = &m.files[file_index(&m, path)];
        assert_eq!(f.status, "renamed", "{path}");
        assert!(line_hunks(&m, path) > 0, "{path}");
    }
    assert_eq!(reasons(&m, "new_a.py"), [], "valid Python");
    assert_eq!(reasons(&m, "new_b.rs"), [Reason::ParseError], "not Rust");
    assert_eq!(reasons(&m, "new_c.go"), [Reason::UnsupportedLanguage]);
    assert_eq!(reasons(&m, "new_d.txt"), [], "prose: no grammar, no reason");
    assert_checks(&s, &Options::default());
}

/// R56: each pair of blobs is charged old plus new. A budget that holds two
/// pairs parses the first two files, and every later file with a pair it has not
/// seen gets `parse_budget_exceeded` and keeps its hunks. A file that holds a
/// pair already parsed reuses that answer, and a file with no grammar still gets
/// its own reason.
#[test]
fn the_aggregate_budget_degrades_later_files_in_file_order() {
    let pair_bytes = |tag: usize| {
        let (a, b) = (py(30 + tag, false), py(30 + tag, true));
        (a.len() + b.len()) as u64
    };
    // Six pairs of nearly equal size. A side is charged the larger of its length
    // and its served bytes (R56), which is a few bytes more than its length for
    // a file this size. A budget one byte short of the three lengths together
    // takes `f1` and `f2` and refuses `f3` whatever the exact charges are:
    // the charge of the first two is at least their lengths.
    let budget = pair_bytes(1) + pair_bytes(2) + pair_bytes(3) - 1;
    let mut base: Vec<(String, Vec<u8>)> = Vec::new();
    let mut head: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 1..=6 {
        base.push((format!("f{i}.py"), py(30 + i, false)));
        head.push((format!("f{i}.py"), py(30 + i, true)));
    }
    // The same two blobs as `f1.py`, under a name that sorts last.
    base.push(("zz.py".into(), py(31, false)));
    head.push(("zz.py".into(), py(31, true)));
    base.push(("go.go".into(), b"package x\n".to_vec()));
    head.push(("go.go".into(), b"package y\n".to_vec()));
    let base_files: Vec<(&str, &[u8])> = base
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    let head_files: Vec<(&str, Option<&[u8]>)> = head
        .iter()
        .map(|(p, b)| (p.as_str(), Some(b.as_slice())))
        .collect();
    let s = scenario(&base_files, &head_files);
    let opts = Options {
        max_total_parse_bytes: budget,
        ..Options::default()
    };
    let m = build(&s, &opts);
    assert_eq!(reasons(&m, "f1.py"), []);
    assert_eq!(reasons(&m, "f2.py"), []);
    for path in ["f3.py", "f4.py", "f5.py", "f6.py"] {
        assert_eq!(reasons(&m, path), [Reason::ParseBudgetExceeded], "{path}");
        assert!(line_hunks(&m, path) > 0, "{path} keeps its line hunks");
    }
    assert_eq!(
        reasons(&m, "zz.py"),
        [],
        "the first answer of the pair is reused"
    );
    assert_eq!(reasons(&m, "go.go"), [Reason::UnsupportedLanguage]);
    // The files are all listed, with their hunks, as with any budget.
    assert_eq!(m.files.len(), 8);
    assert_checks(&s, &opts);
}

/// P4 and R59: a parse reason adds a line to `not_analyzed` and nothing else.
/// The files and the hunks (with their ids) are the same with or without it.
#[test]
fn parse_reasons_never_change_the_hunks() {
    let s = scenario(
        &[
            ("a.py", &py(20, false)),
            ("b.py", b"def a():\n    return 1\n"),
            ("c.go", b"package a\n"),
        ],
        &[
            ("a.py", Some(&py(20, true))),
            ("b.py", Some(b"def a(:\n    return 2\n")),
            ("c.go", Some(b"package b\n")),
        ],
    );
    let full = build(&s, &Options::default());
    let starved = build(
        &s,
        &Options {
            max_total_parse_bytes: 1,
            ..Options::default()
        },
    );
    // R83: a file with a reason in `not_analyzed` has no `test_links`, so the one
    // field that follows the reasons is left out of the comparison, and its
    // dependence is pinned instead.
    let plain = |m: &Model| {
        m.files
            .iter()
            .cloned()
            .map(|mut f| {
                f.test_links = None;
                f
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(plain(&full), plain(&starved));
    assert_eq!(full.hunks, starved.hunks);
    let test_links_of = |m: &Model, path: &str| {
        m.files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .map(|f| f.test_links.is_some())
    };
    assert_eq!(test_links_of(&full, "a.py"), Some(true));
    assert_eq!(test_links_of(&starved, "a.py"), Some(false));
    assert_eq!(reasons(&full, "b.py"), [Reason::ParseError]);
    assert_eq!(reasons(&starved, "b.py"), [Reason::ParseBudgetExceeded]);
    assert_eq!(reasons(&starved, "a.py"), [Reason::ParseBudgetExceeded]);
    assert_eq!(reasons(&starved, "c.go"), [Reason::UnsupportedLanguage]);
}

#[test]
fn options_reject_zero_parse_budget() {
    let s = scenario(&[("a.py", b"x = 1\n")], &[("a.py", Some(b"x = 2\n"))]);
    let opts = Options {
        max_total_parse_bytes: 0,
        ..Options::default()
    };
    match build_model(s.repo.path(), &s.base, &s.head, None, &opts) {
        Err(Error::Usage(m)) => assert!(m.contains("max_total_parse_bytes"), "{m}"),
        other => panic!("expected a usage error, got {other:?}"),
    }
    match check_conservation(s.repo.path(), &build(&s, &Options::default()), &opts) {
        Err(Error::Usage(m)) => assert!(m.contains("max_total_parse_bytes"), "{m}"),
        other => panic!("expected a usage error, got {other:?}"),
    }
}

#[test]
fn default_parse_budget_is_eight_mebibytes() {
    assert_eq!(Options::default().max_total_parse_bytes, 8 * 1024 * 1024);
    // It is serialized, so the analyzer version hashes it (ADR 0012).
    let json = serde_json::to_value(Options::default()).expect("serializes");
    assert_eq!(json["max_total_parse_bytes"], 8 * 1024 * 1024);
}

#[test]
fn default_index_record_cap_is_two_million() {
    assert_eq!(Options::default().max_index_records, 2_000_000);
    // It is serialized, so the analyzer version hashes it (ADR 0012).
    let json = serde_json::to_value(Options::default()).expect("serializes");
    assert_eq!(json["max_index_records"], 2_000_000);
    let more = Options {
        max_index_records: 1,
        ..Options::default()
    };
    assert_ne!(
        review_core::analyzer_version(&more),
        review_core::analyzer_version(&Options::default())
    );
}

#[test]
fn default_graph_read_caps_are_1024_files_and_64_mebibytes() {
    let d = Options::default();
    assert_eq!(
        (d.max_graph_read_files, d.max_graph_read_bytes),
        (1_024, 64 << 20)
    );
    // Both are serialized, so the analyzer version hashes them (ADR 0012).
    let json = serde_json::to_value(&d).expect("serializes");
    assert_eq!(json["max_graph_read_files"], 1_024);
    assert_eq!(json["max_graph_read_bytes"], 64 << 20);
    let files = Options {
        max_graph_read_files: 1,
        ..Options::default()
    };
    let bytes = Options {
        max_graph_read_bytes: 1,
        ..Options::default()
    };
    let (a, b, c) = (
        review_core::analyzer_version(&d),
        review_core::analyzer_version(&files),
        review_core::analyzer_version(&bytes),
    );
    assert!(a != b && a != c && b != c);
}

/// The `parse_reasons` fixture shows each reason on the files that earn it, and
/// every file keeps its line hunks (R59). `check` passes on it.
#[test]
fn the_parse_reasons_scenario_shows_each_reason_and_keeps_every_hunk() {
    let s = review_testkit::parse_reasons();
    let m = build(&s, &Options::default());
    let reasons = |path: &str| -> Vec<Reason> {
        let file = file_index(&m, path);
        m.not_analyzed
            .iter()
            .filter(|n| n.file == file)
            .map(|n| n.reason)
            .collect()
    };
    for ok in ["src/ok.py", "src/ok.rs", "docs/notes.md", "data/rows.json"] {
        assert_eq!(reasons(ok), [], "{ok}");
    }
    for bad in ["src/bad.py", "src/bad.rs", "src/hostile.py"] {
        assert_eq!(reasons(bad), [Reason::ParseError], "{bad}");
    }
    for none in ["tools/extra.go", "Makefile"] {
        assert_eq!(reasons(none), [Reason::UnsupportedLanguage], "{none}");
    }
    for (i, f) in m.files.iter().enumerate() {
        let hunks: Vec<_> = m.hunks.iter().filter(|h| h.file == i).collect();
        assert!(
            hunks.iter().any(|h| h.new_len > 0 || h.old_len > 0),
            "{:?} keeps its line hunks",
            f.new_path
        );
    }
    check_conservation(s.repo.path(), &m, &Options::default()).expect("check passes");
}
