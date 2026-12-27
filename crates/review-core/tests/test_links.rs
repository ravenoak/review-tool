//! Tier 1 of `likely_covers` and `test_links` (M1.5c Task 38, R82 to R84).
//! Fixtures are synthetic, with invented names.

use std::time::Duration;

use review_core::model::Model;
use review_core::model::graph::{
    DocState, Edge, EdgeKind, NodeKind, Provenance, SpanSide, TestKind, test_id,
};
use review_core::{Options, build_model, check_conservation, escape_text};
use review_testkit::{
    Scenario, TreeEnt, test_links_py_tests_dir, test_links_repeated_name, test_links_tests_dir,
    test_links_wide_tests, tree_scenario, with_timeout,
};

/// Two hunks: `one` and `two` change, with unchanged lines between.
const OLD: &str = "pub fn one() -> u8 {\n    1\n}\n\n\n\n\npub fn two() -> u8 {\n    2\n}\n";
const NEW: &str = "pub fn one() -> u8 {\n    10\n}\n\n\n\n\npub fn two() -> u8 {\n    20\n}\n";
const TEST: &str = "// a test\n";

/// A function, then a test module. Lines: 1 is the body of `one`, 4 the
/// attribute of the module, 6 the attribute of the test, 8 the assertion.
const IN_OLD: &str = "pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(super::one(), 1);\n    }\n}\n";
/// The body of `one` changes: a hunk outside the test module.
const IN_OUT: &str = "pub fn one() -> u8 {\n    10\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(super::one(), 1);\n    }\n}\n";
/// The assertion changes: a hunk inside the test module.
const IN_IN: &str = "pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(super::one(), 2);\n    }\n}\n";
/// Both change: two hunks.
const IN_BOTH: &str = "pub fn one() -> u8 {\n    10\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(super::one(), 2);\n    }\n}\n";
/// The attribute line of the test module is the whole hunk.
const IN_ATTR: &str = "pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)] // t\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(super::one(), 1);\n    }\n}\n";
/// The attribute line of the test is the whole hunk.
const IN_TEST_ATTR: &str = "pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test] // t\n    fn t() {\n        assert_eq!(super::one(), 1);\n    }\n}\n";
/// One run of changed lines: the end of `one`, the blank line and the attribute
/// of the module. It starts outside the test range and ends inside it.
const IN_STRADDLE: &str = "pub fn one() -> u8 {\n    1\n} // end\n// note\n#[cfg(test)] // t\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(super::one(), 1);\n    }\n}\n";

/// The test module is followed by code. The tail is one run of changed lines
/// that starts inside the test range (its closing brace) and ends outside it.
const TAIL_OLD: &str = "pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n\npub fn after() -> u8 {\n    3\n}\n";
const TAIL_STRADDLE: &str = "pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n} // end\n// note\npub fn after() -> u8 { // x\n    3\n}\n";
/// The same file with a line inside the module changed: wholly inside.
const TAIL_INSIDE: &str = "pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { }\n}\n\npub fn after() -> u8 {\n    3\n}\n";

fn f(s: &str) -> TreeEnt<'_> {
    TreeEnt::File(s.as_bytes())
}

fn scenario(base: &[(&str, TreeEnt)], head: &[(&str, Option<TreeEnt>)]) -> Scenario {
    let b: Vec<(&[u8], TreeEnt)> = base.iter().map(|(p, e)| (p.as_bytes(), *e)).collect();
    let h: Vec<(&[u8], Option<TreeEnt>)> = head.iter().map(|(p, e)| (p.as_bytes(), *e)).collect();
    tree_scenario(&b, &h)
}

/// `src/a.rs` changes from `old` to `new`, and `others` are in both commits.
fn with_src(old: &str, new: &str, others: &[(&str, TreeEnt)]) -> Scenario {
    let mut base = vec![("src/a.rs", f(old))];
    base.extend_from_slice(others);
    scenario(&base, &[("src/a.rs", Some(f(new)))])
}

fn model_of(s: &Scenario) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

/// The model passes `check`: the independent checks and the recompute.
fn checked(s: &Scenario) -> Model {
    let m = model_of(s);
    check_conservation(s.repo.path(), &m, &Options::default())
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
    m
}

/// The paths of the test nodes, sorted, with their states.
fn tests(m: &Model) -> Vec<(String, DocState)> {
    let mut v: Vec<_> = m
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Test)
        .map(|n| (n.path.clone(), n.state))
        .collect();
    v.sort();
    v
}

fn paths(v: &[(String, DocState)]) -> Vec<&str> {
    v.iter().map(|(p, _)| p.as_str()).collect()
}

fn covers(m: &Model) -> Vec<&Edge> {
    m.edges
        .iter()
        .filter(|e| e.kind == EdgeKind::LikelyCovers)
        .collect()
}

/// `(test path, source path, hunk index)` of each `likely_covers` edge, sorted.
fn links(m: &Model) -> Vec<(String, String, usize)> {
    let mut v: Vec<_> = covers(m)
        .into_iter()
        .map(|e| {
            let node = m.nodes.iter().find(|n| n.id == e.from).expect("a node");
            let (i, h) = m
                .hunks
                .iter()
                .enumerate()
                .find(|(_, h)| h.id == e.to)
                .expect("a hunk");
            let file = &m.files[h.file];
            (
                node.path.clone(),
                file.new_path
                    .clone()
                    .or(file.old_path.clone())
                    .expect("a path"),
                i,
            )
        })
        .collect();
    v.sort();
    v
}

fn file<'a>(m: &'a Model, path: &str) -> &'a review_core::model::ModelFile {
    m.files
        .iter()
        .find(|f| f.new_path.as_deref() == Some(path))
        .unwrap_or_else(|| panic!("no file {path}"))
}

fn test_links_of<'a>(m: &'a Model, path: &str) -> &'a review_core::model::graph::TestLinks {
    file(m, path)
        .test_links
        .as_ref()
        .unwrap_or_else(|| panic!("{path} has no test_links"))
}

fn strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

fn hunk_count(m: &Model, path: &str) -> usize {
    let i = m
        .files
        .iter()
        .position(|f| f.new_path.as_deref() == Some(path))
        .expect("a file");
    m.hunks.iter().filter(|h| h.file == i).count()
}

// ---- tier 1, by name ----

#[test]
fn a_rust_file_with_a_matching_test_file_links_each_hunk() {
    let s = with_src(
        OLD,
        NEW,
        &[
            ("tests/a.rs", f(TEST)),
            ("src/a_test.rs", f(TEST)),
            ("benches/a.rs", f(TEST)),
            // Names that are not the candidates: a longer name, a name that ends
            // in the candidate, another case and another extension.
            ("tests/a.rs2.rs", f(TEST)),
            ("tests/xa.rs", f(TEST)),
            ("tests/A.rs", f(TEST)),
            ("tests/a.py", f(TEST)),
            ("src/a_tester.rs", f(TEST)),
            // A name that starts with a candidate that is not there.
            ("tests/test_a.rs.rs", f(TEST)),
            ("src/a_tests.rs.bak.rs", f(TEST)),
        ],
    );
    let m = checked(&s);
    let nodes = tests(&m);
    assert_eq!(
        paths(&nodes),
        ["benches/a.rs", "src/a_test.rs", "tests/a.rs"]
    );
    assert!(nodes.iter().all(|(_, st)| *st == DocState::Unchanged));
    assert_eq!(hunk_count(&m, "src/a.rs"), 2);
    // Each test links each hunk of the file: three tests, two hunks.
    assert_eq!(covers(&m).len(), 6);
    let want: Vec<(String, String, usize)> = [
        ("benches/a.rs", 0),
        ("benches/a.rs", 1),
        ("src/a_test.rs", 0),
        ("src/a_test.rs", 1),
        ("tests/a.rs", 0),
        ("tests/a.rs", 1),
    ]
    .iter()
    .map(|(t, h)| ((*t).to_owned(), "src/a.rs".to_owned(), *h))
    .collect();
    assert_eq!(links(&m), want);
    for e in covers(&m) {
        // A name match is a guess, and never a proof.
        assert_eq!(e.provenance, Provenance::Approximate);
        assert_eq!(e.evidence_total, 1);
        assert_eq!(e.evidence.len(), 1);
        let h = m.hunks.iter().find(|h| h.id == e.to).expect("a hunk");
        let span = &e.evidence[0];
        assert_eq!(
            (span.file, span.side, span.start, span.len),
            (h.file, SpanSide::New, h.new_start, h.new_len)
        );
    }
    for n in m.nodes.iter().filter(|n| n.kind == NodeKind::Test) {
        assert_eq!(n.id, test_id(TestKind::File, n.path.as_bytes()));
        assert!(n.symbol.is_none());
    }
    let c = test_links_of(&m, "src/a.rs");
    assert_eq!(strs(&c.checked), ["in_file", "name"]);
    assert_eq!(strs(&c.incomplete), ["import_unsupported"]);
    assert_eq!(c.links, 3);
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}

#[test]
fn lib_rs_and_mod_rs_have_no_name_match() {
    let s = scenario(
        &[
            ("src/lib.rs", f(OLD)),
            ("src/x/mod.rs", f(OLD)),
            // None of these is a name match for `lib.rs` or `mod.rs`.
            ("tests/lib.rs", f(TEST)),
            ("tests/mod.rs", f(TEST)),
            ("benches/lib.rs", f(TEST)),
            ("src/lib_test.rs", f(TEST)),
            ("src/x/mod_test.rs", f(TEST)),
            // The module directory of each: its `tests.rs`.
            ("src/tests.rs", f(TEST)),
            ("src/x/tests.rs", f(TEST)),
        ],
        &[("src/lib.rs", Some(f(NEW))), ("src/x/mod.rs", Some(f(NEW)))],
    );
    let m = checked(&s);
    assert_eq!(links(&m).len(), 4);
    assert_eq!(
        links(&m)
            .iter()
            .map(|(t, s, _)| (t.as_str(), s.as_str()))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
        [
            ("src/tests.rs", "src/lib.rs"),
            ("src/x/tests.rs", "src/x/mod.rs")
        ]
    );
}

// ---- in-file tests ----

#[test]
fn an_in_file_cfg_test_links_the_hunks_outside_the_test_module() {
    let m = checked(&with_src(IN_OLD, IN_BOTH, &[]));
    assert_eq!(hunk_count(&m, "src/a.rs"), 2);
    // The test hunk (the second) has no in-file edge; the first has one.
    let nodes = tests(&m);
    assert_eq!(paths(&nodes), ["src/a.rs"]);
    assert_eq!(nodes[0].1, DocState::Modified);
    let n = m
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Test)
        .expect("a node");
    assert_eq!(n.id, test_id(TestKind::InFile, b"src/a.rs"));
    let got = links(&m);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].2, 0, "the hunk outside the test module");
    let e = covers(&m)[0];
    assert_eq!(e.provenance, Provenance::Approximate);
    let c = test_links_of(&m, "src/a.rs");
    assert_eq!(strs(&c.checked), ["in_file", "name"]);
    assert_eq!(c.links, 1);
    assert_eq!(strs(&c.incomplete), ["import_unsupported"]);
    // A test file of the same name adds a second node, and the in-file node
    // stays.
    let m = checked(&with_src(IN_OLD, IN_OUT, &[("tests/a.rs", f(TEST))]));
    assert_eq!(paths(&tests(&m)), ["src/a.rs", "tests/a.rs"]);
}

#[test]
fn a_hunk_inside_the_test_module_has_no_in_file_edge() {
    let m = checked(&with_src(IN_OLD, IN_IN, &[]));
    assert_eq!(hunk_count(&m, "src/a.rs"), 1);
    assert!(tests(&m).is_empty());
    assert!(covers(&m).is_empty());
    let c = test_links_of(&m, "src/a.rs");
    assert_eq!(c.links, 0);
    // The tier ran and found nothing, and the file still never reads "no known
    // test": Rust imports are not read.
    assert_eq!(strs(&c.checked), ["in_file", "name"]);
    assert_eq!(strs(&c.incomplete), ["import_unsupported"]);
}

#[test]
fn a_hunk_on_the_test_attribute_line_has_no_in_file_edge() {
    for new in [IN_ATTR, IN_TEST_ATTR] {
        let m = checked(&with_src(IN_OLD, new, &[]));
        assert_eq!(hunk_count(&m, "src/a.rs"), 1, "{new}");
        assert!(covers(&m).is_empty(), "{new}");
        assert!(tests(&m).is_empty(), "{new}");
    }
    // A control: the same file with an edit outside the test module has an edge.
    let m = checked(&with_src(IN_OLD, IN_OUT, &[]));
    assert_eq!(covers(&m).len(), 1);
}

#[test]
fn a_hunk_that_straddles_the_start_of_a_test_range_has_an_in_file_edge() {
    // A hunk with a line of code is not "entirely inside" a test range.
    let m = checked(&with_src(IN_OLD, IN_STRADDLE, &[]));
    assert_eq!(hunk_count(&m, "src/a.rs"), 1);
    assert_eq!(covers(&m).len(), 1);
    // It is the same at the end of the range: a run that starts in the module
    // and ends in the code after it.
    let m = checked(&with_src(TAIL_OLD, TAIL_STRADDLE, &[]));
    assert_eq!(hunk_count(&m, "src/a.rs"), 1);
    assert_eq!(covers(&m).len(), 1);
    // The control: a line inside the module alone is inside.
    let m = checked(&with_src(TAIL_OLD, TAIL_INSIDE, &[]));
    assert_eq!(hunk_count(&m, "src/a.rs"), 1);
    assert!(covers(&m).is_empty());
}

#[test]
fn crlf_sources_have_the_same_in_file_edges() {
    let crlf = |s: &str| s.replace('\n', "\r\n");
    let m = checked(&with_src(
        &crlf(IN_OLD),
        &crlf(IN_BOTH),
        &[("tests/a.rs", f(TEST))],
    ));
    assert_eq!(hunk_count(&m, "src/a.rs"), 2);
    // The in-file node links the hunk outside; the test file links both.
    assert_eq!(covers(&m).len(), 3);
    let m = checked(&with_src(&crlf(IN_OLD), &crlf(IN_IN), &[]));
    assert!(covers(&m).is_empty());
    let m = checked(&with_src(&crlf(IN_OLD), &crlf(IN_ATTR), &[]));
    assert!(covers(&m).is_empty());
}

// ---- changed, added and deleted test files ----

#[test]
fn a_changed_test_file_is_a_modified_node() {
    let s = scenario(
        &[("src/a.rs", f(OLD)), ("tests/a.rs", f("// one\n"))],
        &[
            ("src/a.rs", Some(f(NEW))),
            ("tests/a.rs", Some(f("// two\n"))),
        ],
    );
    let m = checked(&s);
    assert_eq!(tests(&m), [("tests/a.rs".to_owned(), DocState::Modified)]);
    assert_eq!(covers(&m).len(), 2);
}

#[test]
fn an_added_test_file_is_an_added_node() {
    let s = scenario(
        &[("src/a.rs", f(OLD))],
        &[("src/a.rs", Some(f(NEW))), ("tests/a.rs", Some(f(TEST)))],
    );
    let m = checked(&s);
    assert_eq!(tests(&m), [("tests/a.rs".to_owned(), DocState::Added)]);
    assert_eq!(covers(&m).len(), 2);
}

#[test]
fn a_deleted_test_file_is_no_node() {
    let s = scenario(
        &[
            ("src/a.rs", f(OLD)),
            ("tests/a.rs", f(TEST)),
            ("benches/a.rs", f(TEST)),
        ],
        &[("src/a.rs", Some(f(NEW))), ("tests/a.rs", None)],
    );
    let m = checked(&s);
    // The deleted file is not at the head. The control is the other one.
    assert_eq!(paths(&tests(&m)), ["benches/a.rs"]);
    assert_eq!(test_links_of(&m, "src/a.rs").links, 1);
}

#[test]
fn a_changed_test_file_that_is_also_a_covered_source_is_both() {
    // `src/test_a.rs` is code (only `_test.rs` is a test name in Rust), so it is
    // a source file, and it is the name match of `src/a.rs`.
    let s = scenario(
        &[
            ("src/a.rs", f(OLD)),
            ("src/test_a.rs", f(OLD)),
            ("tests/test_a.rs", f(TEST)),
        ],
        &[("src/a.rs", Some(f(NEW))), ("src/test_a.rs", Some(f(NEW)))],
    );
    let m = checked(&s);
    let got = links(&m);
    let has = |t: &str, s: &str| got.iter().any(|(a, b, _)| a == t && b == s);
    assert!(has("src/test_a.rs", "src/a.rs"));
    assert!(has("tests/test_a.rs", "src/a.rs"));
    assert!(has("tests/test_a.rs", "src/test_a.rs"));
    assert!(!has("src/test_a.rs", "src/test_a.rs"), "never its own test");
    let n = tests(&m);
    assert_eq!(
        n,
        [
            ("src/test_a.rs".to_owned(), DocState::Modified),
            ("tests/test_a.rs".to_owned(), DocState::Unchanged)
        ]
    );
}

// ---- entries that are not regular files ----

#[test]
fn a_symlink_named_like_a_test_is_ignored() {
    let s = with_src(
        OLD,
        NEW,
        &[
            ("tests/a.rs", TreeEnt::Symlink("../src/a.rs")),
            ("benches/a.rs", f(TEST)),
        ],
    );
    let m = checked(&s);
    assert_eq!(paths(&tests(&m)), ["benches/a.rs"]);
    let c = test_links_of(&m, "src/a.rs");
    assert_eq!(c.links, 1);
    assert_eq!(strs(&c.incomplete), ["import_unsupported"]);
}

#[test]
fn a_submodule_named_tests_is_ignored() {
    let s = with_src(
        OLD,
        NEW,
        &[("tests", TreeEnt::Gitlink), ("benches/a.rs", f(TEST))],
    );
    let m = checked(&s);
    assert_eq!(paths(&tests(&m)), ["benches/a.rs"]);
    let c = test_links_of(&m, "src/a.rs");
    assert_eq!(strs(&c.incomplete), ["import_unsupported"]);
    // A submodule named like a test file is no test either.
    let s = with_src(OLD, NEW, &[("tests/a.rs", TreeEnt::Gitlink)]);
    let m = checked(&s);
    assert!(tests(&m).is_empty());
}

#[test]
fn a_blob_and_a_tree_of_one_name_say_bad_object_in_test_links() {
    let s = test_links_repeated_name(OLD.as_bytes(), NEW.as_bytes(), TEST.as_bytes());
    let m = checked(&s);
    let c = test_links_of(&m, "src/a.rs");
    assert_eq!(strs(&c.incomplete), ["bad_object", "import_unsupported"]);
    // One entry is kept, the blob: the model is built, and the link is there.
    assert_eq!(paths(&tests(&m)), ["tests/a.rs"]);
    assert_eq!(c.links, 1);
    // The malformed tree is a fact about this file's directories, not the graph's.
    assert!(
        !m.graph.incomplete.iter().any(|c| c == "bad_object"),
        "{:?}",
        m.graph.incomplete
    );
}

// ---- where the tests are ----

#[test]
fn a_test_file_in_a_deep_ancestor_tests_dir_is_found() {
    let s = scenario(
        &[
            ("crates/x/src/a.rs", f(OLD)),
            ("crates/x/tests/a.rs", f(TEST)),
            ("crates/tests/a.rs", f(TEST)),
            ("tests/a.rs", f(TEST)),
            ("crates/x/src/tests/a.rs", f(TEST)),
            ("crates/x/benches/a.rs", f(TEST)),
            // Not an ancestor of the source file.
            ("crates/y/tests/a.rs", f(TEST)),
            ("other/tests/a.rs", f(TEST)),
            // Not in a test directory.
            ("crates/x/a.rs", f(TEST)),
        ],
        &[("crates/x/src/a.rs", Some(f(NEW)))],
    );
    let m = checked(&s);
    assert_eq!(
        paths(&tests(&m)),
        [
            "crates/tests/a.rs",
            "crates/x/benches/a.rs",
            "crates/x/src/tests/a.rs",
            "crates/x/tests/a.rs",
            "tests/a.rs"
        ]
    );
}

#[test]
fn a_file_with_a_directory_of_its_name_finds_its_tests_rs() {
    let s = scenario(
        &[
            ("src/a.rs", f(OLD)),
            ("src/a/tests.rs", f(TEST)),
            ("src/b/tests.rs", f(TEST)),
        ],
        &[("src/a.rs", Some(f(NEW)))],
    );
    let m = checked(&s);
    assert_eq!(paths(&tests(&m)), ["src/a/tests.rs"]);
}

#[test]
fn a_python_file_has_its_name_tests_and_both_tiers() {
    let old = "def one():\n    return 1\n\n\n\n\ndef two():\n    return 2\n";
    let new = "def one():\n    return 10\n\n\n\n\ndef two():\n    return 20\n";
    let s = scenario(
        &[
            ("pkg/m.py", f(old)),
            ("pkg/test_m.py", f("# t\n")),
            ("tests/m_test.py", f("# t\n")),
            ("tests/test_m.py", f("# t\n")),
            ("test/test_m.py", f("# t\n")),
            ("pkg/m_test.py", f("# t\n")),
            ("tests/m.py", f("# t\n")),
        ],
        &[("pkg/m.py", Some(f(new)))],
    );
    let m = checked(&s);
    assert_eq!(
        paths(&tests(&m)),
        [
            "pkg/m_test.py",
            "pkg/test_m.py",
            "test/test_m.py",
            "tests/m_test.py",
            "tests/test_m.py"
        ]
    );
    let c = test_links_of(&m, "pkg/m.py");
    // Tier 2 (Task 39) reads the imports: both tiers ran, and none of these
    // test files imports anything.
    assert_eq!(strs(&c.checked), ["import", "name"]);
    assert!(c.incomplete.is_empty(), "{:?}", c.incomplete);
    assert_eq!(c.links, 5);
}

// ---- which files have test_links ----

#[test]
fn a_hunk_in_a_test_file_gets_no_edge_and_the_file_has_no_test_links() {
    let s = scenario(
        &[
            ("src/a.rs", f(OLD)),
            ("tests/b.rs", f(OLD)),
            ("tests/a.rs", f(TEST)),
            ("tests/test_b.rs", f(TEST)),
            ("benches/b.rs", f(TEST)),
        ],
        &[("src/a.rs", Some(f(NEW))), ("tests/b.rs", Some(f(NEW)))],
    );
    let m = checked(&s);
    assert!(file(&m, "tests/b.rs").test_links.is_none());
    let test_hunks: std::collections::BTreeSet<&str> = m
        .hunks
        .iter()
        .filter(|h| {
            h.file
                == m.files
                    .iter()
                    .position(|f| f.new_path.as_deref() == Some("tests/b.rs"))
                    .expect("a file")
        })
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(test_hunks.len(), 2);
    assert!(
        covers(&m)
            .iter()
            .all(|e| !test_hunks.contains(e.to.as_str()))
    );
    // The control: the source file still links.
    assert!(test_links_of(&m, "src/a.rs").links >= 1);
    assert_eq!(
        links(&m).iter().filter(|(_, s, _)| s == "src/a.rs").count(),
        2
    );
}

#[test]
fn a_go_file_has_no_test_links() {
    let s = scenario(
        &[
            (
                "src/a.go",
                f("package a\n\nfunc One() int {\n\treturn 1\n}\n"),
            ),
            ("src/a_test.go", f("package a\n")),
            ("tests/a.go", f("package a\n")),
            ("src/b.rs", f(OLD)),
            ("tests/b.rs", f(TEST)),
        ],
        &[
            (
                "src/a.go",
                Some(f("package a\n\nfunc One() int {\n\treturn 2\n}\n")),
            ),
            ("src/b.rs", Some(f(NEW))),
        ],
    );
    let m = checked(&s);
    assert!(file(&m, "src/a.go").test_links.is_none());
    assert_eq!(paths(&tests(&m)), ["tests/b.rs"]);
    // Prose and config files have none either.
    let s = scenario(
        &[
            ("README.md", f("one\n")),
            ("a.toml", f("a = 1\n")),
            ("src/b.rs", f(OLD)),
            ("tests/b.rs", f(TEST)),
        ],
        &[
            ("README.md", Some(f("two\n"))),
            ("a.toml", Some(f("a = 2\n"))),
            ("src/b.rs", Some(f(NEW))),
        ],
    );
    let m = checked(&s);
    assert!(file(&m, "README.md").test_links.is_none());
    assert!(file(&m, "a.toml").test_links.is_none());
    assert!(file(&m, "src/b.rs").test_links.is_some());
}

#[test]
fn a_file_in_not_analyzed_has_no_test_links() {
    // `src/bad.rs` does not parse, so it is in `not_analyzed` with a reason.
    let s = scenario(
        &[
            ("src/bad.rs", f("pub fn one() -> u8 {\n    1\n}\n")),
            ("tests/bad.rs", f(TEST)),
            ("src/a.rs", f(OLD)),
            ("tests/a.rs", f(TEST)),
        ],
        &[
            ("src/bad.rs", Some(f("pub fn one( -> u8 {{{\n    2\n"))),
            ("src/a.rs", Some(f(NEW))),
        ],
    );
    let m = checked(&s);
    assert!(
        m.not_analyzed.iter().any(|n| n.path == "src/bad.rs"),
        "{:?}",
        m.not_analyzed
    );
    assert!(file(&m, "src/bad.rs").test_links.is_none());
    assert_eq!(paths(&tests(&m)), ["tests/a.rs"]);
}

#[test]
fn a_renamed_source_uses_its_new_path() {
    let body: String = (0..40).map(|i| format!("// line {i}\n")).collect();
    let old = format!("{body}pub fn one() -> u8 {{\n    1\n}}\n");
    let new = format!("{body}pub fn one() -> u8 {{\n    2\n}}\n");
    let s = scenario(
        &[
            ("src/old.rs", f(&old)),
            ("tests/old.rs", f(TEST)),
            ("tests/new.rs", f(TEST)),
        ],
        &[("src/old.rs", None), ("src/new.rs", Some(f(&new)))],
    );
    let m = checked(&s);
    assert_eq!(file(&m, "src/new.rs").status, "renamed");
    assert_eq!(paths(&tests(&m)), ["tests/new.rs"]);
    let c = test_links_of(&m, "src/new.rs");
    assert_eq!(c.links, 1);
}

// ---- caps ----

/// A source file `d1/d2/d3/d4/src/a.rs` with `n` test files of its name: three
/// at each of the six levels (`tests/a.rs`, `tests/test_a.rs`, `benches/a.rs`),
/// taken in order.
fn deep_with(n: usize, in_file: bool) -> Scenario {
    let levels = [
        "",
        "d1/",
        "d1/d2/",
        "d1/d2/d3/",
        "d1/d2/d3/d4/",
        "d1/d2/d3/d4/src/",
    ];
    let mut tests: Vec<String> = Vec::new();
    for l in levels {
        for t in ["tests/a.rs", "tests/test_a.rs", "benches/a.rs"] {
            tests.push(format!("{l}{t}"));
        }
    }
    tests.truncate(n);
    let ents: Vec<(&str, TreeEnt)> = tests.iter().map(|p| (p.as_str(), f(TEST))).collect();
    let (old, new) = if in_file {
        (IN_OLD, IN_OUT)
    } else {
        (OLD, NEW)
    };
    // A second changed file with two hunks and no tests: the edge cap of the
    // model (16 for each hunk) is then no tighter than the cap of the file.
    let mut base = vec![("d1/d2/d3/d4/src/a.rs", f(old)), ("zz/b.rs", f(OLD))];
    base.extend(ents);
    scenario(
        &base,
        &[
            ("d1/d2/d3/d4/src/a.rs", Some(f(new))),
            ("zz/b.rs", Some(f(NEW))),
        ],
    )
}

#[test]
fn the_16_test_cap_sets_tests_truncated() {
    // 18 candidates exist; 16 are kept, the smallest paths, and the file says so.
    let m = checked(&deep_with(18, false));
    let kept = tests(&m);
    assert_eq!(kept.len(), 16);
    let mut all: Vec<String> = Vec::new();
    for l in [
        "",
        "d1/",
        "d1/d2/",
        "d1/d2/d3/",
        "d1/d2/d3/d4/",
        "d1/d2/d3/d4/src/",
    ] {
        for t in ["tests/a.rs", "tests/test_a.rs", "benches/a.rs"] {
            all.push(format!("{l}{t}"));
        }
    }
    all.sort();
    assert_eq!(
        paths(&kept),
        all[..16].iter().map(String::as_str).collect::<Vec<_>>()
    );
    let c = test_links_of(&m, "d1/d2/d3/d4/src/a.rs");
    assert_eq!(c.links, 16);
    assert_eq!(
        strs(&c.incomplete),
        ["import_unsupported", "tests_truncated"]
    );
    // At most 16 edges into a hunk.
    assert_eq!(
        covers(&m).len(),
        16 * hunk_count(&m, "d1/d2/d3/d4/src/a.rs")
    );
    // Exactly 16 is no cut.
    let m = checked(&deep_with(16, false));
    assert_eq!(tests(&m).len(), 16);
    assert_eq!(
        strs(&test_links_of(&m, "d1/d2/d3/d4/src/a.rs").incomplete),
        ["import_unsupported"]
    );
}

#[test]
fn the_in_file_node_is_kept_after_the_name_matches_and_dropped_past_16() {
    // 15 name matches and the in-file node are 16: no cut.
    let m = checked(&deep_with(15, true));
    assert_eq!(tests(&m).len(), 16);
    assert!(tests(&m).iter().any(|(p, _)| p == "d1/d2/d3/d4/src/a.rs"));
    assert_eq!(
        strs(&test_links_of(&m, "d1/d2/d3/d4/src/a.rs").incomplete),
        ["import_unsupported"]
    );
    // 16 name matches fill the file: the in-file node is the one dropped.
    let m = checked(&deep_with(16, true));
    assert_eq!(tests(&m).len(), 16);
    assert!(!tests(&m).iter().any(|(p, _)| p == "d1/d2/d3/d4/src/a.rs"));
    assert_eq!(
        strs(&test_links_of(&m, "d1/d2/d3/d4/src/a.rs").incomplete),
        ["import_unsupported", "tests_truncated"]
    );
}

// ---- hostile trees ----

#[test]
fn a_tests_directory_of_249000_entries_stops_at_the_cap_and_says_dir_entries() {
    // `a.rs` is the last of 249,000 entries: past the cap of 65,536, so it is
    // never seen, and the file says why.
    let (m, found) = with_timeout(Duration::from_secs(600), "249,000 entries", || {
        let s = test_links_wide_tests(
            249_000,
            248_999,
            OLD.as_bytes(),
            NEW.as_bytes(),
            TEST.as_bytes(),
        );
        let m = model_of(&s);
        let first =
            test_links_wide_tests(249_000, 0, OLD.as_bytes(), NEW.as_bytes(), TEST.as_bytes());
        (m, model_of(&first))
    });
    let c = test_links_of(&m, "src/a.rs");
    assert_eq!(strs(&c.incomplete), ["dir_entries", "import_unsupported"]);
    assert_eq!(c.links, 0);
    assert!(tests(&m).is_empty());
    // The model is whole: the cut is a fact about this file, not the graph's.
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    // Found among the first entries, the test links, and the cut is still said.
    let c = test_links_of(&found, "src/a.rs");
    assert_eq!(strs(&c.incomplete), ["dir_entries", "import_unsupported"]);
    assert_eq!(c.links, 1);
}

// ---- output ----

#[test]
fn output_is_identical_across_runs_and_tree_order() {
    let files: [(&str, &[u8]); 4] = [
        ("a.rs", TEST.as_bytes()),
        ("test_a.rs", TEST.as_bytes()),
        ("b.rs", TEST.as_bytes()),
        ("a.rs2.rs", TEST.as_bytes()),
    ];
    let json = |as_given: bool| {
        let s = test_links_tests_dir(&files, OLD.as_bytes(), NEW.as_bytes(), as_given);
        let m = checked(&s);
        let test_links: Vec<_> = m.files.iter().map(|f| &f.test_links).collect();
        serde_json::to_string(&(&m.nodes, &m.edges, &m.graph, test_links)).expect("serializes")
    };
    let (sorted, again, unsorted) = (json(false), json(false), json(true));
    assert_eq!(sorted, again, "two runs");
    assert_eq!(sorted, unsorted, "two orders of the entries of one tree");
    assert!(sorted.contains("likely_covers"));
}

#[test]
fn non_utf8_and_control_character_test_paths_are_escaped_with_exact_hex() {
    // The test of `src/<bidi>\xff\x07.rs` is `tests/<bidi>\xff\x07.rs`: a path
    // that is not UTF-8, holds a control character and a bidi mark (U+202E).
    let src: &[u8] = b"src/\xe2\x80\xae\xff\x07.rs";
    let test: &[u8] = b"tests/\xe2\x80\xae\xff\x07.rs";
    let base: Vec<(&[u8], TreeEnt)> = vec![
        (src, TreeEnt::File(OLD.as_bytes())),
        (test, TreeEnt::File(TEST.as_bytes())),
    ];
    let s = tree_scenario(&base, &[(src, Some(TreeEnt::File(NEW.as_bytes())))]);
    let m = checked(&s);
    let n = m
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Test)
        .expect("a test node");
    assert_eq!(n.path, escape_text(test));
    assert_eq!(
        n.path_bytes_hex,
        test.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    assert_eq!(n.id, test_id(TestKind::File, test));
    assert!(
        !n.path.contains('\u{7}'),
        "the control character is escaped"
    );
    assert!(!n.path.contains('\u{202e}'), "the bidi mark is escaped");
    assert_eq!(tests(&m).len(), 1);
}

#[test]
fn a_model_with_test_links_passes_check() {
    // A name match, an in-file node, a changed test file, an added test file and
    // a symlink in one model.
    let s = scenario(
        &[
            ("src/a.rs", f(IN_OLD)),
            ("src/b.rs", f(OLD)),
            ("tests/a.rs", f("// one\n")),
            ("tests/b.rs", f(TEST)),
            ("benches/b.rs", TreeEnt::Symlink("../tests/b.rs")),
        ],
        &[
            ("src/a.rs", Some(f(IN_BOTH))),
            ("src/b.rs", Some(f(NEW))),
            ("tests/a.rs", Some(f("// two\n"))),
            ("src/b_test.rs", Some(f(TEST))),
        ],
    );
    let m = checked(&s);
    assert!(!covers(&m).is_empty());
    assert!(tests(&m).iter().any(|(_, st)| *st == DocState::Added));
    assert!(tests(&m).iter().any(|(_, st)| *st == DocState::Modified));
    // The files that have test_links are the two source files.
    let with: Vec<&str> = m
        .files
        .iter()
        .filter(|f| f.test_links.is_some())
        .filter_map(|f| f.new_path.as_deref())
        .collect();
    assert_eq!(with, ["src/a.rs", "src/b.rs"]);
}

#[test]
fn a_rust_file_never_says_no_known_test() {
    // With links, without, with an in-file node and with a cut.
    let cases: Vec<Scenario> = vec![
        with_src(OLD, NEW, &[]),
        with_src(OLD, NEW, &[("tests/a.rs", f(TEST))]),
        with_src(IN_OLD, IN_IN, &[]),
        with_src(IN_OLD, IN_OUT, &[]),
        deep_with(18, false),
    ];
    for s in cases {
        let m = checked(&s);
        for f in &m.files {
            if let Some(c) = &f.test_links {
                assert!(
                    c.incomplete.iter().any(|r| r == "import_unsupported"),
                    "{:?}: {c:?}",
                    f.new_path
                );
            }
        }
        assert!(m.files.iter().any(|f| f.test_links.is_some()));
    }
}

// ---- tier 2: Python imports (R85) ----

/// Two hunks: `one` and `two` change, with unchanged lines between.
const PY_OLD: &str = "def one():\n    return 1\n\n\n\n\ndef two():\n    return 2\n";
const PY_NEW: &str = "def one():\n    return 10\n\n\n\n\ndef two():\n    return 20\n";

/// `pkg/m.py` changes, and `others` are in both commits.
fn py_with(others: &[(&str, TreeEnt)]) -> Scenario {
    let mut base = vec![("pkg/m.py", f(PY_OLD))];
    base.extend_from_slice(others);
    scenario(&base, &[("pkg/m.py", Some(f(PY_NEW)))])
}

/// The provenance of each edge from the test node at `path`, sorted.
fn provenance_of(m: &Model, path: &str) -> Vec<Provenance> {
    let id = m
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Test && n.path == path)
        .unwrap_or_else(|| panic!("no test node {path}"))
        .id
        .clone();
    let mut v: Vec<Provenance> = covers(m)
        .into_iter()
        .filter(|e| e.from == id)
        .map(|e| e.provenance)
        .collect();
    v.sort_by_key(|p| format!("{p:?}"));
    v
}

#[test]
fn a_test_that_imports_the_module_is_linked_inferred() {
    let s = py_with(&[
        ("tests/test_other.py", f("import os\nimport pkg.m\n")),
        // None of these reaches `pkg.m`: another module, another package, a
        // longer name (an item of a module is no module) and a near name.
        (
            "tests/test_unrelated.py",
            f("import pkg.z\nimport other.m\nimport pkg.m.extra\nimport pkg.mm\n"),
        ),
        ("tests/test_prefix.py", f("from pkg import mm\nimport pk\n")),
    ]);
    let m = checked(&s);
    assert_eq!(paths(&tests(&m)), ["tests/test_other.py"]);
    assert_eq!(hunk_count(&m, "pkg/m.py"), 2);
    assert_eq!(covers(&m).len(), 2, "one test, two hunks");
    // An import is a weaker sign than a name: `inferred`, and no more.
    assert_eq!(
        provenance_of(&m, "tests/test_other.py"),
        [Provenance::Inferred, Provenance::Inferred]
    );
    for e in covers(&m) {
        assert_eq!(e.evidence_total, 1);
        assert_eq!(e.evidence.len(), 1);
    }
    let n = m
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Test)
        .expect("a node");
    assert_eq!(n.id, test_id(TestKind::File, b"tests/test_other.py"));
    assert_eq!(n.state, DocState::Unchanged);
    let c = test_links_of(&m, "pkg/m.py");
    assert_eq!(strs(&c.checked), ["import", "name"]);
    assert!(c.incomplete.is_empty(), "{:?}", c.incomplete);
    assert_eq!(c.links, 1);
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}

#[test]
fn a_name_match_wins_over_an_import_match() {
    let s = py_with(&[
        ("tests/test_m.py", f("import pkg.m\n")),
        ("tests/test_o.py", f("import pkg.m\n")),
    ]);
    let m = checked(&s);
    assert_eq!(paths(&tests(&m)), ["tests/test_m.py", "tests/test_o.py"]);
    // One node for a test file, whichever tier found it, and one edge for each
    // hunk: the name match is kept and the import adds nothing.
    assert_eq!(covers(&m).len(), 4);
    assert_eq!(
        provenance_of(&m, "tests/test_m.py"),
        [Provenance::Approximate, Provenance::Approximate]
    );
    assert_eq!(
        provenance_of(&m, "tests/test_o.py"),
        [Provenance::Inferred, Provenance::Inferred]
    );
    let c = test_links_of(&m, "pkg/m.py");
    assert_eq!(c.links, 2);
    assert!(c.incomplete.is_empty());
}

#[test]
fn a_relative_import_is_skipped() {
    let s = py_with(&[(
        "tests/test_r.py",
        f("from . import m\nfrom .m import one\nfrom .. import pkg\nfrom ..pkg.m import two\n"),
    )]);
    let m = checked(&s);
    assert!(tests(&m).is_empty());
    assert!(covers(&m).is_empty());
    let c = test_links_of(&m, "pkg/m.py");
    // A relative import is no cut: the scan read all of the file.
    assert_eq!(strs(&c.checked), ["import", "name"]);
    assert!(c.incomplete.is_empty(), "{:?}", c.incomplete);
    assert_eq!(c.links, 0);
}

#[test]
fn an_item_import_reaches_the_module() {
    let s = py_with(&[
        ("tests/test_a.py", f("from pkg import m\n")),
        ("tests/test_b.py", f("from pkg.m import one, two\n")),
        ("tests/test_c.py", f("from pkg.m import (\n    one,\n)\n")),
        // `one` is an item of `pkg`: `pkg.one` is no module, and `pkg` itself is
        // no file here.
        ("tests/test_d.py", f("from pkg import one\n")),
    ]);
    let m = checked(&s);
    assert_eq!(
        paths(&tests(&m)),
        ["tests/test_a.py", "tests/test_b.py", "tests/test_c.py"]
    );
    assert_eq!(test_links_of(&m, "pkg/m.py").links, 3);
}

#[test]
fn an_import_of_a_package_reaches_its_init() {
    let init_old = "VERSION = 1\n\n\n\n\nNAME = 'x'\n";
    let init_new = "VERSION = 2\n\n\n\n\nNAME = 'y'\n";
    let s = scenario(
        &[
            ("pkg/__init__.py", f(init_old)),
            ("app/src/zed/__init__.py", f(init_old)),
            ("tests/test_a.py", f("import pkg\n")),
            ("tests/test_b.py", f("from pkg import thing\n")),
            // `pkg.sub` is a module of the package, not the package.
            ("tests/test_c.py", f("import pkg.sub\n")),
            ("tests/test_d.py", f("import other.pkg\n")),
            ("tests/test_e.py", f("import zed\n")),
            ("tests/test_f.py", f("import src.zed\n")),
        ],
        &[
            ("pkg/__init__.py", Some(f(init_new))),
            ("app/src/zed/__init__.py", Some(f(init_new))),
        ],
    );
    let m = checked(&s);
    let by_source = |source: &str| -> Vec<String> {
        let mut v: Vec<String> = links(&m)
            .into_iter()
            .filter(|(_, s, _)| s == source)
            .map(|(t, _, _)| t)
            .collect();
        v.dedup();
        v
    };
    assert_eq!(
        by_source("pkg/__init__.py"),
        ["tests/test_a.py", "tests/test_b.py"]
    );
    assert_eq!(
        by_source("app/src/zed/__init__.py"),
        ["tests/test_e.py", "tests/test_f.py"]
    );
    assert_eq!(test_links_of(&m, "pkg/__init__.py").links, 2);
}

#[test]
fn a_1_mib_single_import_line_says_imports_truncated() {
    // One line of about a million bytes and thousands of names: the first 256 are
    // kept, the rest are not read, and the file says so.
    let list = |first: &str, last: &str| {
        let mut line = format!("import {first}");
        let mut i = 0;
        while line.len() < 1_000_000 {
            line.push_str(&format!(", n{i}"));
            i += 1;
        }
        line.push_str(last);
        line.push('\n');
        line
    };
    let early = list("pkg.m", "");
    let late = list("os", ", pkg.m");
    assert!(early.len() < 1 << 20 && late.len() < 1 << 20);
    for (body, linked) in [(&early, 1), (&late, 0)] {
        let m = checked(&py_with(&[("tests/test_big.py", f(body))]));
        let c = test_links_of(&m, "pkg/m.py");
        assert_eq!(c.links, linked);
        assert_eq!(strs(&c.incomplete), ["imports_truncated"]);
    }
}

#[test]
fn a_file_of_100000_import_lines_is_cut_at_4096() {
    let lines = |at: usize| -> String {
        (0..100_000)
            .map(|i| {
                if i == at {
                    "import pkg.m\n"
                } else {
                    "import a\n"
                }
            })
            .collect()
    };
    let (early, late) = (lines(100), lines(5_000));
    let m = checked(&py_with(&[("tests/test_many.py", f(&early))]));
    let c = test_links_of(&m, "pkg/m.py");
    assert_eq!(c.links, 1);
    assert_eq!(strs(&c.incomplete), ["imports_truncated"]);
    let m = checked(&py_with(&[("tests/test_many.py", f(&late))]));
    let c = test_links_of(&m, "pkg/m.py");
    assert_eq!(c.links, 0, "past the 4,096th line");
    assert_eq!(strs(&c.incomplete), ["imports_truncated"]);
}

#[test]
fn an_unsorted_tree_gives_the_same_links() {
    let files: [(&str, &[u8]); 4] = [
        ("test_d.py", b"import pkg.m\n"),
        ("test_m.py", b"import os\n"),
        ("test_b.py", b"import pkg.m\n"),
        ("x_test.py", b"from pkg import m\n"),
    ];
    let json = |as_given: bool| {
        let s = test_links_py_tests_dir(&files, PY_OLD.as_bytes(), PY_NEW.as_bytes(), as_given);
        let m = checked(&s);
        let test_links: Vec<_> = m.files.iter().map(|f| &f.test_links).collect();
        serde_json::to_string(&(&m.nodes, &m.edges, &m.graph, test_links)).expect("serializes")
    };
    let (sorted, again, unsorted) = (json(false), json(false), json(true));
    assert_eq!(sorted, again, "two runs");
    assert_eq!(sorted, unsorted, "two orders of the entries of one tree");
    assert!(sorted.contains("inferred") && sorted.contains("approximate"));
}

#[test]
fn a_python_file_with_no_links_and_no_incomplete_says_so_in_the_model() {
    let m = checked(&py_with(&[("tests/test_z.py", f("import os\n"))]));
    let c = test_links_of(&m, "pkg/m.py");
    assert_eq!(strs(&c.checked), ["import", "name"]);
    assert!(c.incomplete.is_empty());
    assert_eq!(c.links, 0);
    // That is what the JSON says, and it is the only state in which the words
    // "no known test (checked: import, name)" are true.
    let json = serde_json::to_string(&file(&m, "pkg/m.py").test_links).expect("serializes");
    assert_eq!(
        json,
        r#"{"checked":["import","name"],"incomplete":[],"links":0}"#
    );
}

#[test]
fn an_import_inside_a_docstring_gives_an_inferred_link_and_is_documented() {
    // KNOWN FALSE LINK (R85, ADR 0026): the scan reads lines, not Python, so an
    // import in a docstring or a string is taken as an import. The edge is
    // `inferred`, and it costs one extra link under the cap of 16.
    let body = "\"\"\"Notes.\n\nimport pkg.m\n\"\"\"\n";
    let m = checked(&py_with(&[("tests/test_doc.py", f(body))]));
    assert_eq!(paths(&tests(&m)), ["tests/test_doc.py"]);
    assert_eq!(
        provenance_of(&m, "tests/test_doc.py"),
        [Provenance::Inferred, Provenance::Inferred]
    );
}

#[test]
fn the_same_model_twice_is_byte_identical() {
    let s = py_with(&[
        ("tests/test_m.py", f("import pkg.m\n")),
        ("tests/test_o.py", f("from pkg import m\n")),
        ("tests/test_p.py", f("import pkg.m\n")),
    ]);
    let json = || serde_json::to_vec(&model_of(&s)).expect("serializes");
    let (a, b) = (json(), json());
    assert_eq!(a, b);
    assert!(String::from_utf8(a).expect("utf-8").contains("inferred"));
}

#[test]
fn a_model_with_import_links_passes_check() {
    // A name match, an import match, a relative import, a changed test file that
    // imports, an added test file that imports, and a symlink in one model.
    let s = scenario(
        &[
            ("pkg/m.py", f(PY_OLD)),
            ("pkg/n.py", f(PY_OLD)),
            ("tests/test_m.py", f("import pkg.m\n")),
            ("tests/test_o.py", f("import pkg.n\n# one\n")),
            ("tests/test_r.py", f("from . import m\n")),
            ("tests/test_s.py", TreeEnt::Symlink("import pkg.m")),
        ],
        &[
            ("pkg/m.py", Some(f(PY_NEW))),
            ("pkg/n.py", Some(f(PY_NEW))),
            (
                "tests/test_o.py",
                Some(f("import pkg.n\nimport pkg.m\n# two\n")),
            ),
            ("tests/test_new.py", Some(f("from pkg import n\n"))),
        ],
    );
    let m = checked(&s);
    let nodes = tests(&m);
    assert_eq!(
        nodes,
        [
            ("tests/test_m.py".to_owned(), DocState::Unchanged),
            ("tests/test_new.py".to_owned(), DocState::Added),
            ("tests/test_o.py".to_owned(), DocState::Modified),
        ]
    );
    assert_eq!(test_links_of(&m, "pkg/m.py").links, 2);
    assert_eq!(test_links_of(&m, "pkg/n.py").links, 2);
    // A hunk in a test file gets nothing, and the file has no test_links.
    assert!(file(&m, "tests/test_o.py").test_links.is_none());
    assert!(file(&m, "tests/test_new.py").test_links.is_none());
    assert!(
        covers(&m)
            .iter()
            .all(|e| m.hunks.iter().any(|h| h.id == e.to && h.file < 2))
    );
}

// ---- the M1.5c fixtures (Task 40) ----

/// Each new fixture is in both registries, so the loops that open every
/// scenario, run `check` and compare with the I1 oracle cover it.
#[test]
fn the_m1_5c_fixtures_are_in_the_registries() {
    for name in ["test_links", "test_links_py"] {
        assert!(
            review_testkit::openable_scenarios()
                .iter()
                .any(|(n, _)| *n == name),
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

/// The model of each fixture passes `check`, with the files, test nodes and
/// edges that the fixture says it has.
#[test]
fn the_m1_5c_fixtures_model_and_pass_check() {
    for (name, s, files) in [
        ("test_links", review_testkit::test_links(), 4),
        ("test_links_py", review_testkit::test_links_py(), 3),
    ] {
        let m = checked(&s);
        assert_eq!(m.files.len(), files, "{name}");
        assert_eq!(m.config.error, None, "{name}");
        assert!(!tests(&m).is_empty(), "{name}: no test node");
        assert!(!covers(&m).is_empty(), "{name}: no likely_covers edge");
        assert!(
            m.files.iter().any(|f| f.test_links.is_some()),
            "{name}: no test_links"
        );
        assert!(m.graph.incomplete.is_empty(), "{name}");
    }
}

#[test]
fn the_test_links_fixture_links_what_its_comment_says() {
    let m = checked(&review_testkit::test_links());
    // A name match, an in-file node, and the changed test file as a modified node.
    assert_eq!(
        tests(&m),
        [
            ("src/a.rs".to_owned(), DocState::Modified),
            ("tests/a.rs".to_owned(), DocState::Unchanged),
            ("tests/b.rs".to_owned(), DocState::Modified),
        ]
    );
    let by_test = |name: &str| -> Vec<String> {
        links(&m)
            .into_iter()
            .filter(|(t, ..)| t == name)
            .map(|(_, src, _)| src)
            .collect()
    };
    // `tests/a.rs` links the three hunks of `src/a.rs`, the in-file node the two
    // outside the test module, and `tests/b.rs` the one hunk of `src/b.rs`.
    assert_eq!(by_test("tests/a.rs"), ["src/a.rs"; 3]);
    assert_eq!(by_test("src/a.rs"), ["src/a.rs"; 2]);
    assert_eq!(by_test("tests/b.rs"), ["src/b.rs"]);
    let c = |p: &str| test_links_of(&m, p).clone();
    assert_eq!((c("src/a.rs").links, c("src/b.rs").links), (2, 1));
    // `lib.rs` has no name match, and no test module.
    assert_eq!(c("src/lib.rs").links, 0);
    for p in ["src/a.rs", "src/b.rs", "src/lib.rs"] {
        assert_eq!(strs(&c(p).checked), ["in_file", "name"], "{p}");
        assert_eq!(strs(&c(p).incomplete), ["import_unsupported"], "{p}");
    }
    // A test file has no test_links of its own.
    assert!(file(&m, "tests/b.rs").test_links.is_none());
    for e in covers(&m) {
        assert_eq!(e.provenance, Provenance::Approximate);
    }
}

#[test]
fn the_test_links_py_fixture_links_what_its_comment_says() {
    let m = checked(&review_testkit::test_links_py());
    assert_eq!(
        paths(&tests(&m)),
        [
            "pantry/inner/tests/test_deep.py",
            "tests/test_rates.py",
            "tests/test_stock.py",
        ]
    );
    let by_test = |name: &str| -> Vec<String> {
        links(&m)
            .into_iter()
            .filter(|(t, ..)| t == name)
            .map(|(_, src, _)| src)
            .collect()
    };
    assert_eq!(
        by_test("pantry/inner/tests/test_deep.py"),
        ["pantry/inner/deep.py"]
    );
    assert_eq!(by_test("tests/test_rates.py"), ["pantry/rates.py"]);
    // The import is the only link of `items.py`: the relative import and the
    // symlink named `test_items.py` give none.
    assert_eq!(by_test("tests/test_stock.py"), ["pantry/items.py"]);
    assert_eq!(
        provenance_of(&m, "tests/test_stock.py"),
        [Provenance::Inferred]
    );
    assert_eq!(
        provenance_of(&m, "tests/test_rates.py"),
        [Provenance::Approximate]
    );
    for p in ["pantry/rates.py", "pantry/items.py", "pantry/inner/deep.py"] {
        let c = test_links_of(&m, p);
        assert_eq!(strs(&c.checked), ["import", "name"], "{p}");
        assert!(c.incomplete.is_empty(), "{p}: {:?}", c.incomplete);
        assert_eq!(c.links, 1, "{p}");
    }
}
