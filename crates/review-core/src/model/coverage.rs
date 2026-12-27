//! The coverage stage: which test files may cover a changed source file, at the
//! head (R82 to R84, ADR 0026). RED stub: it finds nothing.

use super::coverage_rules::Cand;
use super::governs::FilePaths;
use super::graph::{Coverage, Edge, MAX_COVERS_EDGES, MAX_TEST_NODES, Node};
use super::language::Language;
use super::{ModelFile, ModelHunk};
use crate::Repo;
use crate::linediff::LineHunk;

/// Most test nodes that cover one source file (R82).
pub(crate) const MAX_TESTS_PER_FILE: usize = 16;

/// Most entries of directories the stage lists in one model (R84): 16 directories
/// of the cap of one.
pub(crate) const MAX_COVER_ENTRIES_TOTAL: usize = 1_048_576;

/// Most lookups of a name in a directory in one model.
pub(crate) const MAX_COVER_PROBES: usize = 4_194_304;

#[cfg(test)]
thread_local! {
    /// How many tree objects the stage listed on this thread.
    pub(crate) static LISTINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The caps a test runs the stage with, on this thread, in place of the real
    /// ones.
    pub(crate) static TEST_NODES: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_TEST_NODES) };
    pub(crate) static COVER_EDGES: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COVERS_EDGES) };
    pub(crate) static ENTRIES_TOTAL: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_COVER_ENTRIES_TOTAL) };
    pub(crate) static PROBES_TOTAL: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COVER_PROBES) };
}

/// What the builder knows about the tests inside one Rust file (R84).
pub(crate) struct TestInfo {
    /// The head side had more test items than the ranges hold, or its walk failed.
    pub cut: bool,
    /// For each hunk of the file, in order: it lies wholly in a test range.
    pub inside: Vec<bool>,
}

pub(crate) struct CoverIn<'a> {
    pub repo: &'a Repo,
    pub head: gix::ObjectId,
    pub paths: &'a [FilePaths<'a>],
    pub files: &'a [ModelFile],
    pub hunks: &'a [ModelHunk],
    pub has_reason: &'a [bool],
    pub tests: &'a [Option<TestInfo>],
}

pub(crate) struct CoverOut {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub coverage: Vec<Option<Coverage>>,
    pub incomplete: Vec<&'static str>,
}

/// The hunks of a file that lie wholly in a test range.
pub(crate) fn hunks_in_tests(_src: &[u8], _ranges: &[(u32, u32)], hunks: &[LineHunk]) -> Vec<bool> {
    vec![false; hunks.len()]
}

/// The candidates of a file with the ancestors left open.
fn templates(_lang: Language, _path: &[u8]) -> Vec<Cand> {
    Vec::new()
}

pub(crate) fn cover(input: &CoverIn<'_>) -> CoverOut {
    let _ = (
        MAX_TESTS_PER_FILE,
        MAX_COVER_ENTRIES_TOTAL,
        MAX_COVER_PROBES,
        MAX_COVERS_EDGES,
        MAX_TEST_NODES,
        templates(Language::Rust, b""),
    );
    CoverOut {
        nodes: Vec::new(),
        edges: Vec::new(),
        coverage: vec![None; input.files.len()],
        incomplete: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use review_testkit::{Scenario, TreeEnt, coverage_shared_dirs, tree_scenario, with_timeout};

    use super::super::coverage_rules::{Rel, python_candidates, rust_candidates};
    use super::super::graph::{EdgeKind, NodeKind};
    use super::*;
    use crate::{Model, Options, build_model};

    const OLD: &str = "pub fn one() -> u8 {\n    1\n}\n\n\n\n\npub fn two() -> u8 {\n    2\n}\n";
    const NEW: &str = "pub fn one() -> u8 {\n    10\n}\n\n\n\n\npub fn two() -> u8 {\n    20\n}\n";
    const TEST: &str = "// a test\n";

    fn f(s: &str) -> TreeEnt<'_> {
        TreeEnt::File(s.as_bytes())
    }

    fn scenario(base: &[(&str, TreeEnt)], head: &[(&str, Option<TreeEnt>)]) -> Scenario {
        let b: Vec<(&[u8], TreeEnt)> = base.iter().map(|(p, e)| (p.as_bytes(), *e)).collect();
        let h: Vec<(&[u8], Option<TreeEnt>)> =
            head.iter().map(|(p, e)| (p.as_bytes(), *e)).collect();
        tree_scenario(&b, &h)
    }

    fn model_of(s: &Scenario) -> Model {
        build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
            .unwrap_or_else(|e| panic!("build_model: {e}"))
    }

    fn incomplete<'a>(m: &'a Model, path: &str) -> Vec<&'a str> {
        let f = m
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .unwrap_or_else(|| panic!("no file {path}"));
        f.coverage
            .as_ref()
            .unwrap_or_else(|| panic!("{path} has no coverage"))
            .incomplete
            .iter()
            .map(String::as_str)
            .collect()
    }

    fn links(m: &Model, path: &str) -> usize {
        m.files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .and_then(|f| f.coverage.as_ref())
            .map_or(usize::MAX, |c| c.links)
    }

    fn line_hunk(new_start: usize, new_len: usize) -> LineHunk {
        LineHunk {
            old_start: 0,
            old_len: 0,
            new_start,
            new_len,
        }
    }

    /// R84: the hunks of a file that lie wholly in a test range. A hunk that
    /// straddles an edge of a range is not inside (it has code outside), a pure
    /// deletion is inside only when its point is strictly inside a range, and
    /// white space never counts as code.
    #[test]
    fn hunks_in_tests_table() {
        let lf =
            "fn a() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n\nfn b() {}\n";
        // Lines: 0 `fn a`, 1 blank, 2 attribute, 3 `mod tests {`, 4 `#[test]`,
        // 5 `fn t`, 6 `}`, 7 blank, 8 `fn b`.
        for src in [lf.to_owned(), lf.replace('\n', "\r\n")] {
            let at = src.find("#[cfg(test)]").expect("the attribute");
            let end = src
                .find("}\r\n\r\nfn b")
                .or(src.find("}\n\nfn b"))
                .expect("the end")
                + 1;
            let ranges = [(at as u32, end as u32)];
            // (new_start, new_len, inside)
            let table: &[(usize, usize, bool, &str)] = &[
                (0, 1, false, "code before the module"),
                (2, 1, true, "the attribute line of the module"),
                (3, 1, true, "the module header"),
                (4, 1, true, "an indented test attribute"),
                (5, 2, true, "the end of the module"),
                (6, 1, true, "the closing brace"),
                (2, 5, true, "the whole module"),
                (
                    1,
                    2,
                    true,
                    "a blank line and the attribute: white space is not code",
                ),
                (0, 3, false, "straddles the start"),
                (6, 3, false, "straddles the end"),
                (7, 1, false, "a blank line after the module"),
                (8, 1, false, "code after the module"),
                (1, 1, false, "a blank line before the attribute"),
                // A pure deletion: strictly inside a range.
                (0, 0, false, "a deletion at the top"),
                (2, 0, false, "a deletion before the attribute is outside"),
                (3, 0, true, "a deletion inside the module"),
                (4, 0, true, "a deletion before the test attribute"),
                (6, 0, true, "a deletion before the closing brace"),
                (7, 0, false, "a deletion after the module"),
                (9, 0, false, "a deletion at the end of the file"),
                // Out of range: no panic.
                (100, 3, false, "past the file"),
                (100, 0, false, "a deletion past the file"),
            ];
            for (start, len, want, what) in table {
                let got = hunks_in_tests(src.as_bytes(), &ranges, &[line_hunk(*start, *len)]);
                assert_eq!(
                    got,
                    [*want],
                    "{what} ({start}, {len}) crlf={}",
                    src.contains('\r')
                );
            }
            // No ranges: nothing is inside. Several hunks answer in order.
            assert_eq!(
                hunks_in_tests(src.as_bytes(), &[], &[line_hunk(3, 1), line_hunk(4, 0)]),
                [false, false]
            );
            assert_eq!(
                hunks_in_tests(
                    src.as_bytes(),
                    &ranges,
                    &[line_hunk(0, 1), line_hunk(4, 1), line_hunk(8, 1)]
                ),
                [false, true, false]
            );
        }
        // An empty file and an empty list.
        assert_eq!(hunks_in_tests(b"", &[(0, 0)], &[line_hunk(0, 0)]), [false]);
        assert!(hunks_in_tests(b"a\n", &[(0, 1)], &[]).is_empty());
    }

    /// The stage asks the rules about the last two components of a path and
    /// opens the ancestors itself (so the cost of a file is not the depth of its
    /// path). That is the same list as the rules give for the whole path.
    #[test]
    fn a_template_expands_to_the_candidates_of_the_full_path() {
        let paths: &[&[u8]] = &[
            b"a.rs",
            b"src/a.rs",
            b"a/b/c/d.rs",
            b"src/lib.rs",
            b"src/x/mod.rs",
            b"main.rs",
            b"a/b.rs",
            b"Makefile",
            b"\xff/\x07.rs",
            b"pkg/m.py",
            b"pkg/__init__.py",
            b"__init__.py",
            b"a/b/c/__init__.py",
            b"x/y/z/m_test.py",
            b"noext",
            b"a/.rs",
        ];
        for path in paths {
            for lang in [Language::Rust, Language::Python] {
                let full = match lang {
                    Language::Rust => rust_candidates(path),
                    Language::Python => python_candidates(path),
                };
                let components = path.iter().filter(|&&b| b == b'/').count();
                let mut got: Vec<Cand> = Vec::new();
                for t in templates(lang, path) {
                    match t.dir {
                        Rel::Under { child, .. } => {
                            for depth in 0..=components {
                                got.push(Cand {
                                    dir: Rel::Under { depth, child },
                                    name: t.name.clone(),
                                });
                            }
                        }
                        _ => got.push(t),
                    }
                }
                let key = |c: &Cand| format!("{:?}", (&c.dir, &c.name));
                let (mut a, mut b): (Vec<_>, Vec<_>) = (
                    got.iter().map(key).collect(),
                    full.iter().map(key).collect(),
                );
                a.sort();
                b.sort();
                assert_eq!(a, b, "{lang:?} {}", String::from_utf8_lossy(path));
            }
        }
    }

    fn three_tests() -> Scenario {
        scenario(
            &[
                ("src/a.rs", f(OLD)),
                ("tests/a.rs", f(TEST)),
                ("benches/a.rs", f(TEST)),
                ("src/a_test.rs", f(TEST)),
            ],
            &[("src/a.rs", Some(f(NEW)))],
        )
    }

    #[test]
    fn the_node_cap_sets_coverage_edges() {
        let s = three_tests();
        let free = model_of(&s);
        assert_eq!(
            free.nodes
                .iter()
                .filter(|n| n.kind == NodeKind::Test)
                .count(),
            3
        );
        assert!(free.graph.incomplete.is_empty(), "{:?}", free.graph);
        TEST_NODES.with(|c| c.set(2));
        let m = model_of(&s);
        let nodes: Vec<&str> = m
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Test)
            .map(|n| n.path.as_str())
            .collect();
        // The first two in the order of the paths; the third has no node, and so
        // none of its edges.
        assert_eq!(nodes.len(), 2, "{nodes:?}");
        assert_eq!(m.graph.incomplete, ["coverage_edges"]);
        let covers: Vec<_> = m
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::LikelyCovers)
            .collect();
        assert_eq!(covers.len(), 4);
        assert!(
            covers
                .iter()
                .all(|e| m.nodes.iter().any(|n| n.id == e.from))
        );
        // The file says it has fewer links than tests, so it never reads
        // "no known test".
        assert_eq!(links(&m, "src/a.rs"), 2);
        assert_eq!(
            incomplete(&m, "src/a.rs"),
            ["import_unsupported", "tests_truncated"]
        );
    }

    #[test]
    fn the_edge_cap_sets_coverage_edges() {
        let s = three_tests();
        COVER_EDGES.with(|c| c.set(3));
        let m = model_of(&s);
        // 2 hunks: the first test takes 2 edges, the second 1, and the third none
        // and has no node.
        let covers = m
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::LikelyCovers)
            .count();
        assert_eq!(covers, 3);
        assert_eq!(
            m.nodes.iter().filter(|n| n.kind == NodeKind::Test).count(),
            2
        );
        assert_eq!(m.graph.incomplete, ["coverage_edges"]);
        assert_eq!(links(&m, "src/a.rs"), 2);
        assert_eq!(
            incomplete(&m, "src/a.rs"),
            ["import_unsupported", "tests_truncated"]
        );
    }

    /// One tree object is named by 1,000 directories and holds `tests`, which is
    /// one tree object too: three trees are listed in all, however many
    /// directories name them.
    #[test]
    fn a_1000_directory_tree_shared_is_read_once() {
        let s = coverage_shared_dirs(1000, OLD.as_bytes(), NEW.as_bytes(), TEST.as_bytes());
        // Measured: under a minute in a debug build; the limit is far above.
        let (m, listed) = with_timeout(Duration::from_secs(600), "1,000 directories", move || {
            LISTINGS.with(|c| c.set(0));
            let m = model_of(&s);
            (m, LISTINGS.with(std::cell::Cell::get))
        });
        assert_eq!(listed, 3, "the root, the shared directory and its tests");
        assert_eq!(m.files.len(), 1000);
        assert!(
            m.files
                .iter()
                .all(|f| f.coverage.as_ref().is_some_and(|c| c.links == 1))
        );
        assert_eq!(
            m.nodes.iter().filter(|n| n.kind == NodeKind::Test).count(),
            1000
        );
    }

    /// A path 1,024 directories deep, with a `tests` directory at every level:
    /// each directory is listed once, and so is each `tests`.
    #[test]
    fn a_1024_deep_path_with_a_tests_dir_at_every_level() {
        let dirs = |k: usize| "d/".repeat(k);
        let mut paths = vec![format!("{}a.rs", dirs(1024))];
        for k in 0..=1024 {
            paths.push(format!("{}tests/a.rs", dirs(k)));
        }
        let base: Vec<(&str, TreeEnt)> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.as_str(), if i == 0 { f(OLD) } else { f(TEST) }))
            .collect();
        let s = scenario(&base, &[(paths[0].as_str(), Some(f(NEW)))]);
        let (m, listed) = with_timeout(Duration::from_secs(600), "1,024 deep", move || {
            LISTINGS.with(|c| c.set(0));
            let m = model_of(&s);
            (m, LISTINGS.with(std::cell::Cell::get))
        });
        // 1,025 directories (the root and 1,024) and 1,025 `tests` of them.
        assert_eq!(listed, 2 * 1025);
        let path = format!("{}a.rs", dirs(1024));
        assert_eq!(links(&m, &path), 16);
        assert_eq!(
            incomplete(&m, &path),
            ["import_unsupported", "tests_truncated"]
        );
    }

    /// The entries the stage may list in all: past them a directory is not read,
    /// and every file that needed it says `dir_entries`.
    #[test]
    fn the_entry_budget_stops_the_directories_after_it() {
        let s = three_tests();
        ENTRIES_TOTAL.with(|c| c.set(2));
        let m = model_of(&s);
        // The root has 3 entries: two are listed (a cut), the budget is then spent
        // and no other directory is read.
        assert_eq!(
            incomplete(&m, "src/a.rs"),
            ["dir_entries", "import_unsupported"]
        );
        assert_eq!(links(&m, "src/a.rs"), 0);
        assert!(m.nodes.iter().all(|n| n.kind != NodeKind::Test));
    }

    /// The lookups of names the stage may make in all: a file that does not fit
    /// is not looked up at all, and neither is a later one.
    #[test]
    fn the_lookup_budget_stops_the_files_after_it() {
        // Each file looks up its 3 same-directory names and 2 in `tests/`.
        let s = scenario(
            &[
                ("src/a.rs", f(OLD)),
                ("src/b.rs", f(OLD)),
                ("src/c.rs", f(OLD)),
                ("tests/a.rs", f(TEST)),
                ("tests/b.rs", f(TEST)),
                ("tests/c.rs", f(TEST)),
            ],
            &[
                ("src/a.rs", Some(f(NEW))),
                ("src/b.rs", Some(f(NEW))),
                ("src/c.rs", Some(f(NEW))),
            ],
        );
        let free = model_of(&s);
        for p in ["src/a.rs", "src/b.rs", "src/c.rs"] {
            assert_eq!(links(&free, p), 1, "{p}");
            assert_eq!(incomplete(&free, p), ["import_unsupported"], "{p}");
        }
        PROBES_TOTAL.with(|c| c.set(7));
        let m = model_of(&s);
        assert_eq!(links(&m, "src/a.rs"), 1);
        assert_eq!(incomplete(&m, "src/a.rs"), ["import_unsupported"]);
        for p in ["src/b.rs", "src/c.rs"] {
            assert_eq!(links(&m, p), 0, "{p}");
            assert_eq!(
                incomplete(&m, p),
                ["dir_entries", "import_unsupported"],
                "{p}"
            );
        }
    }
}
