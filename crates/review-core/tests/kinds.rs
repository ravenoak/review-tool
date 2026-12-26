//! The change kinds `whitespace_only`, `moved` and `mechanical`, as the engine
//! sets them (M1.4, ADR 0023, R61 to R67). The unit tests of each rule are in
//! the modules; these tests read the public model.

use review_core::model::{Model, ModelHunk};
use review_core::{ChangeKind, Flag, Options, build_model, check_conservation};
use review_testkit::{RepoBuilder, Scenario, openable_scenarios};

fn build_with(s: &Scenario, opts: &Options) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, opts)
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

fn build(s: &Scenario) -> Model {
    build_with(s, &Options::default())
}

/// `check` passes on the model of `s` (it rebuilds the model, so a forged label
/// would fail here).
fn check(s: &Scenario, m: &Model) {
    check_conservation(s.repo.path(), m, &Options::default())
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
}

fn file_index(m: &Model, path: &str) -> usize {
    m.files
        .iter()
        .position(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
        .unwrap_or_else(|| panic!("no file {path:?}"))
}

fn hunks_of<'a>(m: &'a Model, path: &str) -> Vec<&'a ModelHunk> {
    let index = file_index(m, path);
    let found: Vec<_> = m.hunks.iter().filter(|h| h.file == index).collect();
    assert!(!found.is_empty(), "{path} has no hunk");
    found
}

fn kinds(m: &Model, path: &str) -> Vec<ChangeKind> {
    hunks_of(m, path).iter().map(|h| h.change_kind).collect()
}

fn all_are(m: &Model, path: &str, kind: ChangeKind) -> bool {
    kinds(m, path).iter().all(|k| *k == kind)
}

fn count(m: &Model, kind: ChangeKind) -> usize {
    m.hunks.iter().filter(|h| h.change_kind == kind).count()
}

/// A scenario from two lists of files. A head entry of `None` removes the file.
fn two_commits(base: &[(&str, &str)], head: &[(&str, Option<&str>)]) -> Scenario {
    let mut repo = RepoBuilder::new();
    for (path, text) in base {
        repo.write(path, text.as_bytes());
    }
    let base = repo.commit("base");
    for (path, text) in head {
        match text {
            Some(text) => repo.write(path, text.as_bytes()),
            None => repo.remove(path),
        }
    }
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

const COMPACT: &str = "fn total(items: &[u32]) -> u32 {\nlet mut sum = 0;\nfor item in items {\nsum += item;\n}\nsum\n}\n";
const SPREAD: &str = "fn total(items: &[u32]) -> u32 {\n    let mut sum = 0;\n\n    for item in items {\n        sum += item;\n    }\n\n    sum\n}\n";

// ---- whitespace_only ----

#[test]
fn a_reindented_rust_function_is_whitespace_only() {
    let s = review_testkit::whitespace_changes();
    let m = build(&s);
    assert!(all_are(&m, "src/layout.rs", ChangeKind::WhitespaceOnly));
    // Each of these changes more than white space, or is not Rust.
    for path in [
        "src/value.rs",
        "src/joined.rs",
        "src/indent.py",
        "src/trailing.txt",
        "src/endings.txt",
    ] {
        assert!(all_are(&m, path, ChangeKind::Edit), "{path}");
    }
    check(&s, &m);
}

/// Rule C of the spike (read `\r\n` as `\n` inside a token) is not taken: a
/// `//` comment token ends with `\r` after the conversion, so its bytes differ
/// and the hunk stays `edit`. Without a comment every token is the same and the
/// white space between them is all ASCII white space, so the hunk is labeled.
/// Both are pinned here so a change in either direction is a decision.
#[test]
fn lf_to_crlf_is_whitespace_only_only_without_a_comment() {
    let plain = "fn a() {\n    let x = 1;\n}\n";
    let commented = "fn a() {\n    // c\n    let x = 1;\n}\n";
    let s = two_commits(
        &[("src/plain.rs", plain), ("src/commented.rs", commented)],
        &[
            ("src/plain.rs", Some(&plain.replace('\n', "\r\n"))),
            ("src/commented.rs", Some(&commented.replace('\n', "\r\n"))),
        ],
    );
    let m = build(&s);
    assert!(all_are(&m, "src/plain.rs", ChangeKind::WhitespaceOnly));
    assert!(all_are(&m, "src/commented.rs", ChangeKind::Edit));
    check(&s, &m);
}

#[test]
fn python_whitespace_is_never_whitespace_only() {
    let s = two_commits(
        &[("a.py", "def f():\n  return 1\n"), ("b.rs", COMPACT)],
        &[
            ("a.py", Some("def f():\n    return 1\n")),
            ("b.rs", Some(SPREAD)),
        ],
    );
    let m = build(&s);
    assert!(all_are(&m, "a.py", ChangeKind::Edit));
    // The control: the same kind of change in Rust is labeled.
    assert!(all_are(&m, "b.rs", ChangeKind::WhitespaceOnly));
    check(&s, &m);
}

#[test]
fn a_markdown_or_txt_file_is_never_moved_or_whitespace_only() {
    let block = "# one\n\nfirst paragraph\nsecond line\n";
    let other = "# two\n\nanother paragraph\nmore text\n";
    let s = two_commits(
        &[
            ("docs/a.md", &format!("{block}\n{other}")),
            ("docs/b.md", "tail\n"),
            ("notes/a.txt", &format!("{block}\n{other}")),
            ("notes/b.txt", "tail\n"),
            ("ws.txt", "alpha\nbeta\n"),
            ("ws.md", "alpha\nbeta\n"),
            ("ok.rs", COMPACT),
        ],
        &[
            ("docs/a.md", Some(other)),
            ("docs/b.md", Some(&format!("tail\n\n{block}"))),
            ("notes/a.txt", Some(other)),
            ("notes/b.txt", Some(&format!("tail\n\n{block}"))),
            ("ws.txt", Some("alpha\n\n\nbeta\n")),
            ("ws.md", Some("alpha\n\n\nbeta\n")),
            ("ok.rs", Some(SPREAD)),
        ],
    );
    let m = build(&s);
    for path in [
        "docs/a.md",
        "docs/b.md",
        "notes/a.txt",
        "notes/b.txt",
        "ws.txt",
        "ws.md",
    ] {
        assert!(all_are(&m, path, ChangeKind::Edit), "{path}");
    }
    // The control: a Rust file of the same commit is labeled.
    assert!(all_are(&m, "ok.rs", ChangeKind::WhitespaceOnly));
    check(&s, &m);
}

/// A generated file is a label and is never parsed (R57), so no proof is made
/// for it: the same re-indent in a file of the `generated` glob stays `edit`.
#[test]
fn a_generated_file_is_not_labeled() {
    let mut repo = RepoBuilder::new();
    repo.write(
        ".review-tool/config.toml",
        b"version = 1\ngenerated = ['gen/**']\n",
    );
    repo.write("gen/layout.rs", COMPACT.as_bytes());
    repo.write("src/layout.rs", COMPACT.as_bytes());
    let base = repo.commit("base");
    repo.write("gen/layout.rs", SPREAD.as_bytes());
    repo.write("src/layout.rs", SPREAD.as_bytes());
    let head = repo.commit("re-indent both");
    let s = Scenario { repo, base, head };
    let m = build(&s);
    assert_eq!(
        hunks_of(&m, "gen/layout.rs")[0].content_kind,
        review_core::ContentKind::Generated
    );
    assert!(all_are(&m, "gen/layout.rs", ChangeKind::Edit));
    // The control: the same change outside the glob is labeled.
    assert!(all_are(&m, "src/layout.rs", ChangeKind::WhitespaceOnly));
    check(&s, &m);
}

// ---- moved ----

const FN_A: &str = "fn alpha(x: u32) -> u32 {\n    x + 1\n}\n";
const FN_B: &str = "fn beta(x: u32) -> u32 {\n    x * 2\n}\n";
const FN_C: &str = "fn gamma(x: u32) -> u32 {\n    x - 3\n}\n";
const FN_D: &str = "fn delta(x: u32) -> u32 {\n    x / 4\n}\n";
const PY_A: &str = "def alpha(x):\n    return x + 1\n";
const PY_B: &str = "def beta(x):\n    return x * 2\n";
const PY_C: &str = "def gamma(x):\n    return x - 3\n";

/// The moved item is on both ends of the move: one removal and one insertion.
fn moved_pair(m: &Model) -> Vec<&ModelHunk> {
    m.hunks
        .iter()
        .filter(|h| h.change_kind == ChangeKind::Moved)
        .collect()
}

#[test]
fn a_moved_function_is_moved_on_both_hunks() {
    for (name, a, b, c, ext) in [
        ("rust", FN_A, FN_B, FN_C, "rs"),
        ("python", PY_A, PY_B, PY_C, "py"),
    ] {
        // Within a file: the middle item goes to the end.
        let path = format!("src/m.{ext}");
        let s = two_commits(
            &[(&path, &format!("{a}\n{b}\n{c}"))],
            &[(&path, Some(&format!("{a}\n{c}\n{b}")))],
        );
        let m = build(&s);
        let moved = moved_pair(&m);
        assert_eq!(moved.len(), 2, "{name} same file: {:?}", m.hunks);
        let removal = moved.iter().filter(|h| h.new_len == 0).count();
        assert_eq!(removal, 1, "{name} same file: one removal, one insertion");
        assert_eq!(m.hunks.len(), 2, "{name} same file");
        check(&s, &m);

        // Across files: the second item goes to the other file.
        let (one, two) = (format!("src/one.{ext}"), format!("src/two.{ext}"));
        let s = two_commits(
            &[(&one, &format!("{a}\n{b}")), (&two, c)],
            &[(&one, Some(a)), (&two, Some(&format!("{c}\n{b}")))],
        );
        let m = build(&s);
        assert_eq!(moved_pair(&m).len(), 2, "{name} cross file: {:?}", m.hunks);
        assert_eq!(kinds(&m, &one), [ChangeKind::Moved], "{name}");
        assert_eq!(kinds(&m, &two), [ChangeKind::Moved], "{name}");
        check(&s, &m);
    }
}

#[test]
fn the_same_item_twice_removed_is_not_moved() {
    // `beta` leaves two files and arrives in a third once: the key occurs twice
    // among the removals, so nothing pairs.
    let s = two_commits(
        &[
            ("src/one.rs", &format!("{FN_A}\n{FN_B}")),
            ("src/two.rs", &format!("{FN_C}\n{FN_B}")),
            ("src/three.rs", "fn other() {\n    ();\n}\n"),
        ],
        &[
            ("src/one.rs", Some(FN_A)),
            ("src/two.rs", Some(FN_C)),
            (
                "src/three.rs",
                Some(&format!("fn other() {{\n    ();\n}}\n\n{FN_B}")),
            ),
        ],
    );
    let m = build(&s);
    assert_eq!(count(&m, ChangeKind::Moved), 0, "{:?}", m.hunks);
    check(&s, &m);
}

#[test]
fn a_hunk_in_t0_stays_edit() {
    // `build.rs` and `policy/` are governance (t0, built in). The control files
    // of the same commit, in `src/`, get the label.
    let s = two_commits(
        &[
            ("build.rs", COMPACT),
            (".github/workflows/ci.yml", "a:\n  b: 1\n"),
            ("policy/m.rs", &format!("{FN_A}\n{FN_D}\n{FN_C}")),
            ("src/layout.rs", COMPACT),
            ("src/m.rs", &format!("{FN_A}\n{FN_B}\n{FN_C}")),
        ],
        &[
            ("build.rs", Some(SPREAD)),
            (".github/workflows/ci.yml", Some("a:\n    b: 1\n")),
            ("policy/m.rs", Some(&format!("{FN_A}\n{FN_C}\n{FN_D}"))),
            ("src/layout.rs", Some(SPREAD)),
            ("src/m.rs", Some(&format!("{FN_A}\n{FN_C}\n{FN_B}"))),
        ],
    );
    let m = build(&s);
    for path in ["build.rs", ".github/workflows/ci.yml", "policy/m.rs"] {
        assert!(all_are(&m, path, ChangeKind::Edit), "{path}");
        assert_eq!(hunks_of(&m, path)[0].tier, review_core::Tier::T0, "{path}");
    }
    assert!(all_are(&m, "src/layout.rs", ChangeKind::WhitespaceOnly));
    assert!(all_are(&m, "src/m.rs", ChangeKind::Moved));
    check(&s, &m);
}

#[test]
fn a_removal_in_t0_and_an_insertion_elsewhere_are_not_labeled_moved() {
    // `beta` leaves `build.rs` (t0) and arrives in `src/two.rs`: both ends must
    // be eligible, so both stay `edit`.
    let s = two_commits(
        &[
            ("build.rs", &format!("{FN_A}\n{FN_B}")),
            ("src/two.rs", FN_C),
        ],
        &[
            ("build.rs", Some(FN_A)),
            ("src/two.rs", Some(&format!("{FN_C}\n{FN_B}"))),
        ],
    );
    let m = build(&s);
    assert_eq!(count(&m, ChangeKind::Moved), 0, "{:?}", m.hunks);

    // The ambiguity count includes the t0 hunk. `beta` moves from `src/one.rs`
    // to `src/two.rs` (a pair, labeled when alone), and `build.rs` also drops
    // it: three hunks, one key twice among the removals, so no pair.
    let alone = two_commits(
        &[
            ("src/one.rs", &format!("{FN_A}\n{FN_B}")),
            ("src/two.rs", FN_C),
        ],
        &[
            ("src/one.rs", Some(FN_A)),
            ("src/two.rs", Some(&format!("{FN_C}\n{FN_B}"))),
        ],
    );
    let m = build(&alone);
    assert_eq!(count(&m, ChangeKind::Moved), 2, "the control is a move");
    let with_t0 = two_commits(
        &[
            ("src/one.rs", &format!("{FN_A}\n{FN_B}")),
            ("src/two.rs", FN_C),
            ("build.rs", &format!("{FN_A}\n{FN_B}")),
        ],
        &[
            ("src/one.rs", Some(FN_A)),
            ("src/two.rs", Some(&format!("{FN_C}\n{FN_B}"))),
            ("build.rs", Some(FN_A)),
        ],
    );
    let m = build(&with_t0);
    assert_eq!(count(&m, ChangeKind::Moved), 0, "{:?}", m.hunks);
    check(&with_t0, &m);
}

/// The labels that the `moved_items` fixture names, case by case (its doc
/// comment lists them). Each case has its own files, so each line is its own
/// expectation.
#[test]
fn moved_items_has_the_labels_the_fixture_names() {
    let s = review_testkit::moved_items();
    let m = build(&s);
    let moved = |path: &str, n: usize| {
        assert_eq!(kinds(&m, path), vec![ChangeKind::Moved; n], "{path}");
    };
    // The same file: a removal at the top and an insertion at the bottom.
    moved("same/rs.rs", 2);
    // Across files, in Rust and in Python (a decorated function and a class).
    moved("cross/from.rs", 1);
    moved("cross/to.rs", 1);
    moved("py/a.py", 1);
    moved("py/b.py", 1);
    // A twin: the key is not exactly once on each side.
    for path in ["twin/a.rs", "twin/b.rs", "twin/c.rs"] {
        assert!(all_are(&m, path, ChangeKind::Edit), "{path}");
    }
    // A t0 path cannot be an end of a move; the control in `src/` can.
    assert_eq!(hunks_of(&m, "build.rs")[0].tier, review_core::Tier::T0);
    assert!(all_are(&m, "build.rs", ChangeKind::Edit));
    assert!(all_are(&m, "src/lib_moved.rs", ChangeKind::Edit));
    moved("src/ctl_from.rs", 1);
    moved("src/ctl_to.rs", 1);
    // Markdown is not parsed for items (comrak is deferred).
    assert!(all_are(&m, "notes/readme_moved.md", ChangeKind::Edit));
    assert_eq!(count(&m, ChangeKind::Moved), 8);
    check(&s, &m);
}

// ---- flags, modes and zero-line hunks ----

#[test]
fn a_flagged_hunk_stays_edit() {
    // The string keeps its bytes and moves right. The added line carries a bidi
    // character, so the hunk is flagged, and a flagged hunk is not eligible.
    let compact = "fn a() {\nlet s = \"x\u{202e}y\";\n}\n";
    let spread = "fn a() {\n    let s = \"x\u{202e}y\";\n}\n";
    let clean_old = "fn b() {\nlet s = \"xy\";\n}\n";
    let clean_new = "fn b() {\n    let s = \"xy\";\n}\n";
    let s = two_commits(
        &[("src/flag.rs", compact), ("src/clean.rs", clean_old)],
        &[
            ("src/flag.rs", Some(spread)),
            ("src/clean.rs", Some(clean_new)),
        ],
    );
    let m = build(&s);
    assert!(all_are(&m, "src/flag.rs", ChangeKind::Edit));
    assert!(
        hunks_of(&m, "src/flag.rs")
            .iter()
            .all(|h| h.flags == [Flag::Bidi])
    );
    // The control: without the character the same change is labeled.
    assert!(all_are(&m, "src/clean.rs", ChangeKind::WhitespaceOnly));
    check(&s, &m);
}

#[test]
fn a_mode_change_stays_edit() {
    let mut repo = RepoBuilder::new();
    repo.write("src/mode.rs", COMPACT.as_bytes());
    repo.write("src/same.rs", COMPACT.as_bytes());
    let base = repo.commit("base");
    repo.write("src/mode.rs", SPREAD.as_bytes());
    repo.chmod_x("src/mode.rs");
    repo.write("src/same.rs", SPREAD.as_bytes());
    let head = repo.commit("re-indent, and make one executable");
    let s = Scenario { repo, base, head };
    let m = build(&s);
    assert!(all_are(&m, "src/mode.rs", ChangeKind::Edit));
    assert!(all_are(&m, "src/same.rs", ChangeKind::WhitespaceOnly));
    check(&s, &m);
}

#[test]
fn a_zero_line_hunk_keeps_its_kind() {
    let s = review_testkit::rename_pure();
    let m = build(&s);
    assert_eq!(kinds(&m, "renamed_a.txt"), [ChangeKind::Renamed]);
    check(&s, &m);
    // A mode change with no edit has a zero-line hunk and stays `edit`.
    let s = review_testkit::mode_only();
    let m = build(&s);
    assert_eq!(kinds(&m, "mode.sh"), [ChangeKind::Edit]);
    check(&s, &m);
}

// ---- ids, mechanical groups ----

/// The ids and fingerprints of a model, in order.
fn identities(m: &Model) -> Vec<(String, String)> {
    m.hunks
        .iter()
        .map(|h| (h.id.clone(), h.fingerprint.clone()))
        .collect()
}

#[test]
fn ids_and_fingerprints_do_not_depend_on_the_kind() {
    // A parse budget of one byte keeps every Rust side from being parsed, so no
    // `whitespace_only` or `moved` label can be proved. The hunks are the same,
    // and so must be their ids and fingerprints.
    let s = two_commits(
        &[
            ("src/layout.rs", COMPACT),
            ("src/m.rs", &format!("{FN_A}\n{FN_B}\n{FN_C}")),
        ],
        &[
            ("src/layout.rs", Some(SPREAD)),
            ("src/m.rs", Some(&format!("{FN_A}\n{FN_C}\n{FN_B}"))),
        ],
    );
    let labeled = build(&s);
    let unlabeled = build_with(
        &s,
        &Options {
            max_total_parse_bytes: 1,
            ..Options::default()
        },
    );
    assert!(count(&labeled, ChangeKind::WhitespaceOnly) > 0);
    assert!(count(&labeled, ChangeKind::Moved) > 0);
    assert_eq!(count(&unlabeled, ChangeKind::WhitespaceOnly), 0);
    assert_eq!(count(&unlabeled, ChangeKind::Moved), 0);
    assert_eq!(identities(&labeled), identities(&unlabeled));

    // A `mechanical` hunk needs a group. The same two files in a repo with two
    // call sites (no group) and in the fixture (a group of twelve) have the
    // same ids.
    let big = review_testkit::mechanical_group_with_deviant();
    let group = build(&big);
    let mut repo = RepoBuilder::new();
    for n in 0..2 {
        repo.write(
            format!("calls/c{n:02}.rs"),
            format!("fn site_{n}() {{\n    log(\"start\");\n}}\n").as_bytes(),
        );
    }
    let base = repo.commit("base");
    for n in 0..2 {
        repo.write(
            format!("calls/c{n:02}.rs"),
            format!("fn site_{n}() {{\n    log_with(Level::Info, \"start\");\n}}\n").as_bytes(),
        );
    }
    let head = repo.commit("head");
    let two = build(&Scenario { repo, base, head });
    assert_eq!(count(&two, ChangeKind::Mechanical), 0);
    for path in ["calls/c00.rs", "calls/c01.rs"] {
        let pick = |m: &Model| -> Vec<(String, String)> {
            hunks_of(m, path)
                .iter()
                .map(|h| (h.id.clone(), h.fingerprint.clone()))
                .collect()
        };
        assert_eq!(pick(&group), pick(&two), "{path}");
        assert_eq!(kinds(&group, path), [ChangeKind::Mechanical], "{path}");
        assert_eq!(kinds(&two, path), [ChangeKind::Edit], "{path}");
    }
}

#[test]
fn a_group_of_twelve_is_mechanical_with_a_confidence() {
    let s = review_testkit::mechanical_group_with_deviant();
    let m = build(&s);
    // n = 12 gives size_pts 7, 42 non-white-space bytes give content_pts 5, 12
    // files give file_pts 3: 7 * 5 * 7 * 1000 / 392 = 625 (R65).
    for n in 0..12 {
        let path = format!("calls/c{n:02}.rs");
        let h = hunks_of(&m, &path);
        assert_eq!(h.len(), 1, "{path}");
        assert_eq!(h[0].change_kind, ChangeKind::Mechanical, "{path}");
        assert_eq!(h[0].confidence_milli, Some(625), "{path}");
    }
    assert_eq!(count(&m, ChangeKind::Mechanical), 12);
    // The deviant (another added line) and the case the key cannot see (a second
    // edit in the same hunk) stay `edit`, and so does the unrelated edit.
    for path in ["calls/c12.rs", "calls/c13.rs", "calls/other.rs"] {
        for h in hunks_of(&m, path) {
            assert_eq!(h.change_kind, ChangeKind::Edit, "{path}");
            assert_eq!(h.confidence_milli, None, "{path}");
        }
    }
    check(&s, &m);
}

#[test]
fn every_registry_scenario_still_passes_check_with_labels() {
    let mut labeled = 0;
    let mut seen = 0;
    for (name, s) in openable_scenarios() {
        if name == "unrelated" {
            continue;
        }
        let m = build(&s);
        check_conservation(s.repo.path(), &m, &Options::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        for h in &m.hunks {
            // The label and the number go together.
            assert_eq!(
                h.confidence_milli.is_some(),
                h.change_kind == ChangeKind::Mechanical,
                "{name}"
            );
        }
        labeled += m
            .hunks
            .iter()
            .filter(|h| !matches!(h.change_kind, ChangeKind::Edit | ChangeKind::Renamed))
            .count();
        seen += 1;
    }
    assert!(seen >= 30, "only {seen} scenarios checked");
    // `whitespace_changes` and `mechanical_group_with_deviant` alone give 13.
    assert!(labeled >= 13, "only {labeled} labeled hunks");
}

// ---- hostile input ----

#[test]
fn many_identical_hunks_group_and_stay_bounded() {
    let files = 600;
    let mut repo = RepoBuilder::new();
    for n in 0..files {
        repo.write(
            format!("calls/c{n:04}.rs"),
            format!("fn site_{n}() {{\n    log(\"start\");\n}}\n").as_bytes(),
        );
    }
    let base = repo.commit("base");
    for n in 0..files {
        repo.write(
            format!("calls/c{n:04}.rs"),
            format!("fn site_{n}() {{\n    log_with(Level::Info, \"start\");\n}}\n").as_bytes(),
        );
    }
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let m = build(&s);
    assert_eq!(m.hunks.len(), files);
    assert_eq!(count(&m, ChangeKind::Mechanical), files);
    let first = m.hunks[0].confidence_milli;
    assert_eq!(first, Some(625));
    assert!(m.hunks.iter().all(|h| h.confidence_milli == first));
    check(&s, &m);

    // Over the hunk cap the later files degrade to one hunk of no lines, which
    // keeps `edit`. The first 100 files still form a group, and the model still
    // passes `check`.
    let opts = Options {
        max_hunks: 100,
        ..Options::default()
    };
    let m = build_with(&s, &opts);
    check_conservation(s.repo.path(), &m, &opts).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(m.hunks.len(), files);
    assert_eq!(count(&m, ChangeKind::Mechanical), 100);
    assert_eq!(count(&m, ChangeKind::Edit), files - 100);
}

#[test]
fn a_large_hunk_of_one_mebibyte_is_hashed_without_error() {
    // 10,000 lines of 100 bytes change in each of three paths that hold the
    // same two blobs: a group of three with a hunk of about a mebibyte on each
    // side.
    let line = |tag: &str, i: usize| format!("{tag} {i:08} {}\n", "x".repeat(100 - 14));
    let old: String = (0..10_000).map(|i| line("old", i)).collect();
    let new: String = (0..10_000).map(|i| line("new", i)).collect();
    assert!(old.len() <= 1024 * 1024);
    let paths = ["big/a.txt", "big/b.txt", "big/c.txt"];
    let base: Vec<(&str, &str)> = paths.iter().map(|p| (*p, old.as_str())).collect();
    let head: Vec<(&str, Option<&str>)> = paths.iter().map(|p| (*p, Some(new.as_str()))).collect();
    let s = two_commits(&base, &head);
    let m = build(&s);
    assert_eq!(m.hunks.len(), 3);
    assert_eq!(count(&m, ChangeKind::Mechanical), 3);
    assert!(m.hunks.iter().all(|h| h.old_len == 10_000));
    check(&s, &m);
}
