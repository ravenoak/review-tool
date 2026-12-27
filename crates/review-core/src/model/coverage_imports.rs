//! Tier 2 of `likely_covers` for Python: which test files import a changed
//! module (R85, ADR 0026).
//!
//! RED stub (Task 39): reads nothing and finds nothing. The real stage comes
//! with the tests that need it.
use std::rc::Rc;

use crate::Repo;

/// The work the matching of imports may do in one model, in units: one for each
/// name and one for each source it is tried against, plus its parts (R85). A
/// round bound, not a measured limit; a deterministic count, so the model does
/// not depend on the machine (I5).
pub(crate) const MAX_MATCH_WORK: usize = 1 << 24;

/// The names of test directories the stage may look at in one model while it
/// collects the test files to read.
pub(crate) const MAX_COLLECT_WORK: usize = 1 << 22;

#[cfg(test)]
thread_local! {
    /// How many test blobs the stage read on this thread (a header read is not one).
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The caps a test runs the stage with, on this thread, in place of the real ones.
    pub(crate) static MATCH_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_MATCH_WORK) };
    pub(crate) static COLLECT_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COLLECT_WORK) };
}

pub(crate) fn match_work() -> usize {
    #[cfg(test)]
    return MATCH_WORK.with(std::cell::Cell::get);
    #[cfg(not(test))]
    MAX_MATCH_WORK
}

pub(crate) fn collect_work() -> usize {
    #[cfg(test)]
    return COLLECT_WORK.with(std::cell::Cell::get);
    #[cfg(not(test))]
    MAX_COLLECT_WORK
}

/// A test file the stage may read: its path, and the blob at it.
pub(crate) struct TestFile {
    pub path: Vec<u8>,
    pub oid: gix::ObjectId,
}

/// What is left of the model-wide read counters (R79 ran first), and the cap of
/// one blob.
pub(crate) struct Limits {
    pub max_blob_bytes: u64,
    pub files_left: usize,
    pub bytes_left: u64,
}

/// What the stage found, and what stopped it.
#[derive(Default)]
pub(crate) struct Tier2 {
    /// For each source, in the order given: the indexes in `files` of the first
    /// 17 test files that import it, in path order.
    pub found: Vec<Vec<usize>>,
    pub read_files: bool,
    pub read_bytes: bool,
    pub imports_truncated: bool,
    pub bad_object: bool,
}

/// Reads `files` in order, each within `limits`, and finds the sources (by path)
/// that each one imports.
pub(crate) fn read_imports(
    _repo: &Repo,
    _limits: &Limits,
    _files: &[Rc<TestFile>],
    sources: &[&[u8]],
) -> Tier2 {
    Tier2 {
        found: vec![Vec::new(); sources.len()],
        ..Tier2::default()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use review_testkit::{Scenario, TreeEnt, tree_scenario, with_timeout};

    use super::*;
    use crate::model::graph::{EdgeKind, NodeKind, Provenance};
    use crate::{Model, Options, build_model, escape_text};

    const PY_OLD: &str = "def one():\n    return 1\n\n\n\n\ndef two():\n    return 2\n";
    const PY_NEW: &str = "def one():\n    return 10\n\n\n\n\ndef two():\n    return 20\n";

    fn f(s: &str) -> TreeEnt<'_> {
        TreeEnt::File(s.as_bytes())
    }

    /// `pkg/m.py` changes (two hunks); `others` are in both commits.
    fn with_module(others: &[(&str, TreeEnt)]) -> Scenario {
        let mut base: Vec<(&[u8], TreeEnt)> = vec![(b"pkg/m.py", f(PY_OLD))];
        base.extend(others.iter().map(|(p, e)| (p.as_bytes(), *e)));
        tree_scenario(&base, &[(b"pkg/m.py", Some(f(PY_NEW)))])
    }

    fn model(s: &Scenario, opts: &Options) -> Model {
        build_model(s.repo.path(), &s.base, &s.head, None, opts)
            .unwrap_or_else(|e| panic!("build_model: {e}"))
    }

    fn cov<'a>(m: &'a Model, path: &str) -> &'a crate::model::graph::Coverage {
        m.files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .and_then(|f| f.coverage.as_ref())
            .unwrap_or_else(|| panic!("{path} has no coverage"))
    }

    fn incomplete<'a>(m: &'a Model, path: &str) -> Vec<&'a str> {
        cov(m, path).incomplete.iter().map(String::as_str).collect()
    }

    fn test_nodes(m: &Model) -> Vec<&str> {
        let mut v: Vec<&str> = m
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Test)
            .map(|n| n.path.as_str())
            .collect();
        v.sort_unstable();
        v
    }

    fn reads_of(s: &Scenario, opts: &Options) -> (Model, usize) {
        READS.with(|c| c.set(0));
        let m = model(s, opts);
        (m, READS.with(std::cell::Cell::get))
    }

    fn opts(files: usize, bytes: u64) -> Options {
        Options {
            max_graph_read_files: files,
            max_graph_read_bytes: bytes,
            ..Options::default()
        }
    }

    /// 10,000 test files import one module: 16 links and `tests_truncated`, and
    /// the work is the counters' and not the number of files. The blob is one
    /// object at 10,000 paths, so it is read once, and the files counter counts
    /// each path.
    #[test]
    fn with_10000_tests_importing_one_module_link_16_and_say_tests_truncated() {
        let paths: Vec<String> = (0..10_000)
            .map(|i| format!("tests/test_{i:05}.py"))
            .collect();
        let ents: Vec<(&str, TreeEnt)> = paths
            .iter()
            .map(|p| (p.as_str(), f("import pkg.m\n")))
            .collect();
        let s = with_module(&ents);
        // Measured: a few seconds in a debug build, most of it building the
        // repository; the limit is far above.
        let (all, read_all, few, read_few) =
            with_timeout(Duration::from_secs(600), "10,000 tests", move || {
                let (all, read_all) = reads_of(&s, &opts(20_000, u64::MAX));
                let (few, read_few) = reads_of(&s, &Options::default());
                (all, read_all, few, read_few)
            });
        assert_eq!(read_all, 1, "one blob at 10,000 paths is read once");
        let c = cov(&all, "pkg/m.py");
        assert_eq!(c.links, 16);
        assert_eq!(c.checked, ["import", "name"]);
        assert_eq!(c.incomplete, ["tests_truncated"]);
        let want: Vec<String> = (0..16).map(|i| format!("tests/test_{i:05}.py")).collect();
        assert_eq!(test_nodes(&all), want, "the first 16 by path bytes");
        let covers: Vec<_> = all
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::LikelyCovers)
            .collect();
        assert_eq!(covers.len(), 32, "16 tests, 2 hunks");
        assert!(covers.iter().all(|e| e.provenance == Provenance::Inferred));
        assert!(
            all.graph.incomplete.is_empty(),
            "{:?}",
            all.graph.incomplete
        );
        // With the default counters only 1,024 paths are counted: the rest says
        // `read_files`.
        assert_eq!(read_few, 1);
        assert_eq!(cov(&few, "pkg/m.py").links, 16);
        assert_eq!(
            incomplete(&few, "pkg/m.py"),
            ["read_files", "tests_truncated"]
        );
    }

    /// A blob over `max_blob_bytes` is sized from its header and never read; the
    /// file says `read_bytes` (it could have named the module).
    #[test]
    fn a_blob_over_max_blob_bytes_is_never_read() {
        let big = format!("import pkg.m\n{}", "#".repeat(1000));
        let s = with_module(&[("tests/test_big.py", f(&big))]);
        let capped = Options {
            max_blob_bytes: 512,
            ..Options::default()
        };
        let (m, reads) = reads_of(&s, &capped);
        assert_eq!(reads, 0, "the header said it was too big");
        assert_eq!(cov(&m, "pkg/m.py").links, 0);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["read_bytes"]);
        // The same blob under the default cap is read and links.
        let (m, reads) = reads_of(&s, &Options::default());
        assert_eq!(reads, 1);
        assert_eq!(cov(&m, "pkg/m.py").links, 1);
        assert!(incomplete(&m, "pkg/m.py").is_empty());
    }

    /// One blob at 5,000 paths: read once, 16 links.
    #[test]
    fn one_blob_at_many_paths_is_read_once() {
        let paths: Vec<String> = (0..5_000)
            .map(|i| format!("tests/test_{i:04}.py"))
            .collect();
        let ents: Vec<(&str, TreeEnt)> = paths
            .iter()
            .map(|p| (p.as_str(), f("import pkg.m\n")))
            .collect();
        let s = with_module(&ents);
        let (m, reads) = with_timeout(Duration::from_secs(600), "5,000 paths", move || {
            reads_of(&s, &opts(6_000, u64::MAX))
        });
        assert_eq!(reads, 1);
        assert_eq!(cov(&m, "pkg/m.py").links, 16);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["tests_truncated"]);
    }

    /// Two changed modules, three tests of known sizes, and a byte cap that is
    /// exactly the first two: the third is not read and says `read_bytes` on each
    /// Python file; a Rust file in the model says nothing of it.
    #[test]
    fn the_read_byte_cap_sets_read_bytes_on_each_python_file() {
        let (a, b, c) = (
            "import pkg.m\n",
            "import pkg.n\n",
            "import pkg.m\nimport pkg.n\n",
        );
        let base: Vec<(&[u8], TreeEnt)> = vec![
            (b"pkg/m.py", f(PY_OLD)),
            (b"pkg/n.py", f(PY_OLD)),
            (b"src/a.rs", f("pub fn one() -> u8 {\n    1\n}\n")),
            (b"tests/test_a.py", f(a)),
            (b"tests/test_b.py", f(b)),
            (b"tests/test_c.py", f(c)),
        ];
        let head: Vec<(&[u8], Option<TreeEnt>)> = vec![
            (b"pkg/m.py", Some(f(PY_NEW))),
            (b"pkg/n.py", Some(f(PY_NEW))),
            (b"src/a.rs", Some(f("pub fn one() -> u8 {\n    2\n}\n"))),
        ];
        let s = tree_scenario(&base, &head);
        let (sa, sb, sc) = (a.len() as u64, b.len() as u64, c.len() as u64);
        let run = |bytes: u64| reads_of(&s, &opts(100, bytes));
        // Exactly two fit.
        let (m, reads) = run(sa + sb);
        assert_eq!(reads, 2);
        for p in ["pkg/m.py", "pkg/n.py"] {
            assert_eq!(incomplete(&m, p), ["read_bytes"], "{p}");
            assert_eq!(cov(&m, p).links, 1, "{p}");
        }
        assert_eq!(incomplete(&m, "src/a.rs"), ["import_unsupported"]);
        // One byte less: the second is not read either.
        let (m, reads) = run(sa + sb - 1);
        assert_eq!(reads, 1);
        assert_eq!(cov(&m, "pkg/m.py").links, 1);
        assert_eq!(cov(&m, "pkg/n.py").links, 0);
        assert_eq!(incomplete(&m, "pkg/n.py"), ["read_bytes"]);
        // All three fit: nothing is said.
        let (m, reads) = run(sa + sb + sc);
        assert_eq!(reads, 3);
        for p in ["pkg/m.py", "pkg/n.py"] {
            assert!(incomplete(&m, p).is_empty(), "{p}");
            assert_eq!(cov(&m, p).links, 2, "{p}");
        }
        // No bytes at all: nothing is read.
        let (m, reads) = run(0);
        assert_eq!(reads, 0);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["read_bytes"]);
    }

    /// The same, for the count of files: 2 of 3 are read, and the third says
    /// `read_files`.
    #[test]
    fn the_read_file_cap_sets_read_files() {
        let s = with_module(&[
            ("tests/test_a.py", f("import pkg.m\n# a\n")),
            ("tests/test_b.py", f("import pkg.m\n# b\n")),
            ("tests/test_c.py", f("import pkg.m\n# c\n")),
        ]);
        let (m, reads) = reads_of(&s, &opts(2, u64::MAX));
        assert_eq!(reads, 2);
        assert_eq!(cov(&m, "pkg/m.py").links, 2);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["read_files"]);
        // Three fit, and nothing is left unread: no code.
        let (m, reads) = reads_of(&s, &opts(3, u64::MAX));
        assert_eq!(reads, 3);
        assert_eq!(cov(&m, "pkg/m.py").links, 3);
        assert!(incomplete(&m, "pkg/m.py").is_empty());
        // None: nothing is read, and it says so.
        let (m, reads) = reads_of(&s, &opts(0, u64::MAX));
        assert_eq!(reads, 0);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["read_files"]);
    }

    /// R79 runs first and what it spent stays spent: the two unchanged files of
    /// `pkg/` cost it 2 files and their bytes, and the stage gets the rest.
    #[test]
    fn the_uses_scan_and_coverage_share_the_counters() {
        let (u1, u2) = ("def u1():\n    return 1\n", "def u2():\n    return 2\n");
        let tests = [
            "import pkg.m\n# a\n",
            "import pkg.m\n# b\n",
            "import pkg.m\n# c\n",
        ];
        let s = with_module(&[
            ("pkg/u1.py", f(u1)),
            ("pkg/u2.py", f(u2)),
            ("tests/test_a.py", f(tests[0])),
            ("tests/test_b.py", f(tests[1])),
            ("tests/test_c.py", f(tests[2])),
        ]);
        // R79 counts 2 paths, so 4 leaves 2 for the tests.
        let (m, reads) = reads_of(&s, &opts(4, u64::MAX));
        assert_eq!(reads, 2);
        assert_eq!(cov(&m, "pkg/m.py").links, 2);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["read_files"]);
        // 5 leaves 3: all are read. A stage that ignored what R79 spent would
        // have read all of them with 4 too.
        let (m, reads) = reads_of(&s, &opts(5, u64::MAX));
        assert_eq!(reads, 3);
        assert!(incomplete(&m, "pkg/m.py").is_empty());
        // The bytes are shared in the same way: R79 read u1 and u2.
        let sizes = |t: &[&str]| t.iter().map(|s| s.len() as u64).sum::<u64>();
        let spent = sizes(&[u1, u2]);
        let (m, reads) = reads_of(&s, &opts(100, spent + sizes(&tests[..2])));
        assert_eq!(reads, 2);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["read_bytes"]);
        let (m, reads) = reads_of(&s, &opts(100, spent + sizes(&tests)));
        assert_eq!(reads, 3);
        assert!(incomplete(&m, "pkg/m.py").is_empty());
        // With nothing left after R79, no test is read.
        let (m, reads) = reads_of(&s, &opts(2, u64::MAX));
        assert_eq!(reads, 0);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["read_files"]);
    }

    /// A symlink and a submodule named like tests are never read.
    #[test]
    fn a_symlink_named_test_x_py_is_never_read() {
        // The target of a symlink is its blob: this one reads like an import.
        let s = with_module(&[
            ("tests/test_x.py", TreeEnt::Symlink("import pkg.m")),
            ("tests/test_y.py", TreeEnt::Gitlink),
            ("tests/x_test.py", TreeEnt::Symlink("import pkg.m")),
        ]);
        let (m, reads) = reads_of(&s, &Options::default());
        assert_eq!(reads, 0);
        assert!(test_nodes(&m).is_empty());
        assert_eq!(cov(&m, "pkg/m.py").links, 0);
        assert!(incomplete(&m, "pkg/m.py").is_empty());
    }

    /// A path over the path limit cannot be a node, so it is not read, and the
    /// file says `dir_entries`: a directory entry it could not take.
    #[test]
    fn a_test_path_over_the_path_limit_is_not_read_and_says_dir_entries() {
        let long = format!("tests/{}_test.py", "x".repeat(5_000));
        let s = with_module(&[(long.as_str(), f("import pkg.m\n"))]);
        let (m, reads) = reads_of(&s, &Options::default());
        assert_eq!(reads, 0);
        assert!(test_nodes(&m).is_empty());
        assert_eq!(incomplete(&m, "pkg/m.py"), ["dir_entries"]);
    }

    /// A match work bound that is spent says `imports_truncated`: some import may
    /// be unmatched.
    #[test]
    fn the_match_work_cap_sets_imports_truncated() {
        let s = with_module(&[
            ("tests/test_a.py", f("import pkg.m\n")),
            ("tests/test_b.py", f("import a.b.c\nimport pkg.m\n")),
        ]);
        let free = model(&s, &Options::default());
        assert_eq!(cov(&free, "pkg/m.py").links, 2);
        assert!(incomplete(&free, "pkg/m.py").is_empty());
        MATCH_WORK.with(|c| c.set(1));
        let m = model(&s, &Options::default());
        assert_eq!(incomplete(&m, "pkg/m.py"), ["imports_truncated"]);
        assert!(cov(&m, "pkg/m.py").links < 2);
    }

    /// The candidate work bound that is spent says `dir_entries`: some test file
    /// of a directory was not looked at.
    #[test]
    fn the_candidate_work_cap_sets_dir_entries() {
        let s = with_module(&[
            ("tests/test_a.py", f("import pkg.m\n")),
            ("tests/test_b.py", f("import pkg.m\n")),
        ]);
        COLLECT_WORK.with(|c| c.set(1));
        let m = model(&s, &Options::default());
        assert_eq!(incomplete(&m, "pkg/m.py"), ["dir_entries"]);
    }

    /// Test files that are not UTF-8 are scanned as bytes, and a path with
    /// control characters, bytes that are not UTF-8 and bidi marks is escaped.
    #[test]
    fn non_utf8_and_control_character_test_paths_are_escaped() {
        let paths: [&[u8]; 2] = [b"tests/test_\xff\x07.py", b"tests/\xe2\x80\xaex_test.py"];
        let body: &[u8] = b"import pkg.m\n\xff\xfe\x00\n";
        let mut base: Vec<(&[u8], TreeEnt)> = vec![(b"pkg/m.py", f(PY_OLD))];
        base.extend(paths.iter().map(|p| (*p, TreeEnt::File(body))));
        let s = tree_scenario(&base, &[(b"pkg/m.py", Some(f(PY_NEW)))]);
        let m = model(&s, &Options::default());
        assert_eq!(cov(&m, "pkg/m.py").links, 2);
        for p in paths {
            let n = m
                .nodes
                .iter()
                .find(|n| n.kind == NodeKind::Test && n.path == escape_text(p))
                .unwrap_or_else(|| panic!("no node for {}", escape_text(p)));
            assert_eq!(
                n.path_bytes_hex,
                p.iter().map(|b| format!("{b:02x}")).collect::<String>()
            );
            assert!(!n.path.contains('\u{7}') && !n.path.contains('\u{202e}'));
        }
    }
}
