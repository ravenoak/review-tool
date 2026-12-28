//! Tier 2 of `likely_covers` for Python: which test files import a changed
//! module (R85, ADR 0026).
//!
//! The caller (`test_links.rs`) collects the test files, in path order, from the
//! directories that tier 1 read. This stage reads them, one blob at a time, and
//! matches what they import against the changed Python modules.
//!
//! * Counters. The reads are counted against what the `uses` scan (R79) left of
//!   `max_graph_read_files` and `max_graph_read_bytes`, the way that scan counts
//!   them: a file is counted for each path, before anything is read; its size
//!   comes from the object header, and a blob over `max_blob_bytes` is skipped
//!   without a read; a blob that would pass the byte cap stops the stage; bytes
//!   are counted once for a blob that sits at many paths, which is read and
//!   scanned once. A stop leaves every later file unread, and the caller says
//!   `read_files` or `read_bytes` on every Python source: any of them could have
//!   been imported by a file that was not read. A skipped blob says `read_bytes`
//!   in the same way, and an object that cannot be read says `bad_object`.
//! * Imports. `python_imports` reads each blob once, as bytes: a blob that is not
//!   UTF-8, or not text, gives the names of its import lines and nothing else.
//!   A bound that cut a scan (4,096 import lines, 256 names in a line, the
//!   bytes of the names) says `imports_truncated` on every Python source: the
//!   names that were cut could have been any of them.
//! * Matching. A source is indexed by the last component of its module, so a
//!   name is tried against the sources that end like it and not against all
//!   of them. A name reaches a source by the suffix rule of `import_reaches`,
//!   computed on the path (`path_reach_python`), so no list of components is built.
//!   A source that has 17 test files is full: it is dropped from the index and
//!   asks for no more, because a 17th test already means `tests_truncated`
//!   whatever comes after. A blob's sources are found once, so a blob at 5,000
//!   paths costs one matching and 5,000 short walks over what it reaches. The
//!   work is counted (`MAX_MATCH_WORK`, a count of names, sources tried, name
//!   parts and one unit for each 16 bytes of path read, never a clock). A try
//!   reads the path from its end as far as the name has parts, so a deep path
//!   costs no more than its file name, and a long component is read whole and
//!   charged for its bytes. When the work is spent the stage stops and says
//!   `imports_truncated`.
//! * A known false link. The scan reads lines, not Python, so an import line in a
//!   docstring or a string is an import. The edge is `inferred` and costs one
//!   extra link under the cap of 16.
use std::collections::BTreeMap;

use super::test_links_rules::{module_last, path_reach_python, python_imports};
use crate::Repo;

/// The work the matching of imports may do in one model, in units: one for each
/// name and one for each source it is tried against, plus its parts, and one for
/// each 16 bytes of path read (R85). A
/// round bound, not a measured limit; a deterministic count, so the model does
/// not depend on the machine (I5).
pub(crate) const MAX_MATCH_WORK: usize = 1 << 24;

/// The bytes of a path that count as one unit of match work: a try that reads a
/// long path (one long component is read whole) costs more than a try that
/// reads a few bytes. Measured in a debug build: 93 us for a 4,000-byte name,
/// 0.5 us for a short path, so 16 bytes cost about as much as a unit.
const BYTES_PER_UNIT: usize = 16;

/// The names of test files the stage may look at in one model while it collects
/// the files to read (one for each name, and one for each directory).
pub(crate) const MAX_COLLECT_WORK: usize = 1 << 22;

/// The test files kept for one source: one more than the 16 a source may link,
/// so that a 17th is known.
pub(crate) const KEEP: usize = 17;

#[cfg(test)]
thread_local! {
    /// How many test blobs the stage read on this thread (a header read is not one).
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The caps a test runs the stage with, on this thread, in place of the real ones.
    pub(crate) static MATCH_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_MATCH_WORK) };
    pub(crate) static COLLECT_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COLLECT_WORK) };
}

fn match_work() -> usize {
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
    /// `KEEP` test files that import it, in path order.
    pub found: Vec<Vec<usize>>,
    pub read_files: bool,
    pub read_bytes: bool,
    pub imports_truncated: bool,
    pub bad_object: bool,
}

/// The sources that the names of one blob reach, sorted, each once; `None` when
/// the work is spent. A source that is full is dropped from `by_last` as it is
/// met. `seen` marks the sources of this blob (by `stamp`).
struct Matcher<'a> {
    by_last: BTreeMap<&'a [u8], Vec<u32>>,
    sources: &'a [&'a [u8]],
    full: Vec<bool>,
    seen: Vec<u32>,
    work: usize,
    cap: usize,
}

impl Matcher<'_> {
    fn reach(&mut self, mut names: Vec<Vec<u8>>, stamp: u32) -> Option<Vec<u32>> {
        names.sort_unstable();
        names.dedup();
        let mut hit: Vec<u32> = Vec::new();
        for name in &names {
            self.work = self.work.saturating_add(1);
            if self.work > self.cap {
                return None;
            }
            let parts = name.iter().filter(|&&b| b == b'.').count() + 1;
            let last = name.rsplit(|&b| b == b'.').next().unwrap_or_default();
            let Some(bucket) = self.by_last.get_mut(last) else {
                continue;
            };
            let mut i = 0;
            while i < bucket.len() {
                self.work = self.work.saturating_add(1 + parts);
                if self.work > self.cap {
                    return None;
                }
                let s = bucket[i] as usize;
                if self.full[s] {
                    bucket.swap_remove(i);
                    continue;
                }
                i += 1;
                if self.seen[s] != stamp {
                    // `module_last` checked the language of this source when it was indexed.
                    let (reached, read) = path_reach_python(name, self.sources[s]);
                    // The bytes of the path that were read are work too.
                    self.work = self.work.saturating_add(read / BYTES_PER_UNIT);
                    if self.work > self.cap {
                        return None;
                    }
                    if reached {
                        self.seen[s] = stamp;
                        hit.push(bucket[i - 1]);
                    }
                }
            }
        }
        hit.sort_unstable();
        Some(hit)
    }
}

/// Reads `files` in order, each within `limits`, and finds the `sources` (by
/// path) that each one imports.
pub(crate) fn read_imports(
    repo: &Repo,
    limits: &Limits,
    files: &[TestFile],
    sources: &[&[u8]],
) -> Tier2 {
    let mut out = Tier2 {
        found: vec![Vec::new(); sources.len()],
        ..Tier2::default()
    };
    let mut by_last: BTreeMap<&[u8], Vec<u32>> = BTreeMap::new();
    for (i, path) in sources.iter().enumerate() {
        if let (Some(last), Ok(i)) = (module_last(path), u32::try_from(i)) {
            by_last.entry(last).or_default().push(i);
        }
    }
    // No source can be imported (a root `__init__.py`): nothing to look for.
    if by_last.is_empty() {
        return out;
    }
    let mut matcher = Matcher {
        by_last,
        sources,
        full: vec![false; sources.len()],
        seen: vec![0; sources.len()],
        work: 0,
        cap: match_work(),
    };
    let (mut files_used, mut bytes_used) = (0usize, 0u64);
    // By blob: the sources it reaches, or `None` for a blob that was skipped.
    let mut probes: BTreeMap<gix::ObjectId, Option<Vec<u32>>> = BTreeMap::new();
    for (t, file) in files.iter().enumerate() {
        if files_used >= limits.files_left {
            out.read_files = true;
            break;
        }
        files_used += 1;
        if !probes.contains_key(&file.oid) {
            // The size comes from the header: a blob over the cap is never read.
            let size = match repo.blob_size(file.oid) {
                Ok(size) => size,
                Err(_) => {
                    out.bad_object = true;
                    probes.insert(file.oid, None);
                    continue;
                }
            };
            if size > limits.max_blob_bytes {
                out.read_bytes = true;
                probes.insert(file.oid, None);
                continue;
            }
            if bytes_used.saturating_add(size) > limits.bytes_left {
                out.read_bytes = true;
                break;
            }
            bytes_used = bytes_used.saturating_add(size);
            let Ok(src) = repo.read_blob(file.oid) else {
                out.bad_object = true;
                probes.insert(file.oid, None);
                continue;
            };
            #[cfg(test)]
            READS.with(|c| c.set(c.get() + 1));
            // A header that lied about the size: the bytes are not trusted.
            let len = u64::try_from(src.len()).unwrap_or(u64::MAX);
            if len > limits.max_blob_bytes {
                out.bad_object = true;
                probes.insert(file.oid, None);
                continue;
            }
            bytes_used = bytes_used.saturating_add(len.saturating_sub(size));
            let (names, cut) = python_imports(&src);
            drop(src);
            out.imports_truncated |= cut;
            let stamp = u32::try_from(probes.len() + 1).unwrap_or(u32::MAX);
            let Some(reached) = matcher.reach(names, stamp) else {
                out.imports_truncated = true;
                break;
            };
            probes.insert(file.oid, Some(reached));
        }
        let Some(Some(reached)) = probes.get_mut(&file.oid) else {
            continue;
        };
        // Each source this blob reaches takes the path, until it is full. A file
        // is never its own test.
        reached.retain(|&s| {
            let s = s as usize;
            if matcher.full[s] {
                return false;
            }
            if sources[s] != file.path.as_slice() {
                out.found[s].push(t);
                matcher.full[s] = out.found[s].len() >= KEEP;
            }
            !matcher.full[s]
        });
    }
    out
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

    fn cov<'a>(m: &'a Model, path: &str) -> &'a crate::model::graph::TestLinks {
        m.files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .and_then(|f| f.test_links.as_ref())
            .unwrap_or_else(|| panic!("{path} has no test_links"))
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
    fn the_uses_scan_and_test_links_share_the_counters() {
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

    /// R85: a `from` list in parentheses is read across lines, so a test that
    /// imports its module that way is linked, and nothing is said. A list that
    /// never closes is read as far as it goes and says `imports_truncated`.
    #[test]
    fn a_parenthesized_from_list_across_lines_links_the_module() {
        let s = with_module(&[("tests/test_other.py", f("from pkg import (\n    m,\n)\n"))]);
        let (m, reads) = reads_of(&s, &Options::default());
        assert_eq!(reads, 1);
        assert_eq!(test_nodes(&m), ["tests/test_other.py"]);
        assert_eq!(cov(&m, "pkg/m.py").links, 1);
        assert!(incomplete(&m, "pkg/m.py").is_empty());
        // Comments, a trailing comma and an alias on later lines.
        let s = with_module(&[(
            "tests/test_other.py",
            f("from pkg import (  # the module\n    n as x,  # not it\n    m as y,\n)\n"),
        )]);
        let m = model(&s, &Options::default());
        assert_eq!(cov(&m, "pkg/m.py").links, 1);
        assert!(incomplete(&m, "pkg/m.py").is_empty());
        // A parenthesis that never closes: the names read are used, and the file
        // says the scan was cut.
        let s = with_module(&[("tests/test_other.py", f("from pkg import (\n    m,\n"))]);
        let m = model(&s, &Options::default());
        assert_eq!(cov(&m, "pkg/m.py").links, 1);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["imports_truncated"]);
        // A backslash continues the statement.
        let s = with_module(&[("tests/test_other.py", f("import os, \\\n    pkg.m\n"))]);
        let m = model(&s, &Options::default());
        assert_eq!(cov(&m, "pkg/m.py").links, 1);
        assert!(incomplete(&m, "pkg/m.py").is_empty());
    }

    /// R85: a second statement after a `;` is read, so `import os; import pkg.m`
    /// links the module. A `;` in a comment starts nothing.
    #[test]
    fn a_statement_after_a_semicolon_links_the_module() {
        let s = with_module(&[("tests/test_other.py", f("import os; import pkg.m\n"))]);
        let (m, reads) = reads_of(&s, &Options::default());
        assert_eq!(reads, 1);
        assert_eq!(test_nodes(&m), ["tests/test_other.py"]);
        assert_eq!(cov(&m, "pkg/m.py").links, 1);
        assert!(incomplete(&m, "pkg/m.py").is_empty());
        let s = with_module(&[("tests/test_other.py", f("import os  # x; import pkg.m\n"))]);
        let m = model(&s, &Options::default());
        assert_eq!(cov(&m, "pkg/m.py").links, 0);
    }

    /// F5: a try of a name against a source is charged for the bytes of the path
    /// it reads, one unit for each 16, on top of the name and its parts. A path
    /// of 4,005 bytes whose directory is one long component is read whole to
    /// say that `a` is not that component, and costs 250 units more than a short
    /// path does. Without the charge, the work bound would allow millions of such
    /// tries.
    #[test]
    fn a_try_on_a_long_path_is_charged_for_the_bytes_it_reads() {
        let work = |source: &[u8]| {
            let sources: Vec<&[u8]> = vec![source];
            let mut by_last: BTreeMap<&[u8], Vec<u32>> = BTreeMap::new();
            by_last.insert(b"m", vec![0]);
            let mut matcher = Matcher {
                by_last,
                sources: &sources,
                full: vec![false],
                seen: vec![0],
                work: 0,
                cap: usize::MAX,
            };
            let hit = matcher
                .reach(vec![b"a.m".to_vec()], 1)
                .expect("under the cap");
            assert!(hit.is_empty(), "`a.m` is not `x.../m.py`");
            matcher.work
        };
        // One unit for the name, then one for the source and 2 for the parts of
        // `a.m`. `x/m.py` is 6 bytes, so no unit for them.
        assert_eq!(work(b"x/m.py"), 1 + 1 + 2);
        let long = [vec![b'x'; 4_000], b"/m.py".to_vec()].concat();
        assert_eq!(long.len(), 4_005);
        assert_eq!(work(&long), 1 + 1 + 2 + 4_005 / 16);
        // A deep path of short components is read only as far as the name has
        // parts: `m` and `d`, 6 bytes.
        let deep = [b"d/".repeat(2_000), b"m.py".to_vec()].concat();
        assert_eq!(work(&deep), 1 + 1 + 2);
    }

    /// G1: the matcher does not check the language of a source again. A source
    /// reaches `by_last` only after `module_last` has checked it, and the check
    /// of an extension that a filesystem folds (`.py` and a dotless i, which is
    /// `.pyi`) scans and copies the whole path, which no unit of work paid for.
    /// The count is `FOLDED`, a deterministic counter, not a clock. 1,000 names
    /// tried against 100 such sources must fold nothing (the names sort before the
    /// one that reaches them, so none is skipped as seen).
    #[test]
    fn the_matcher_does_not_fold_the_path_of_a_source_it_tries() {
        let long = [b"d/".repeat(2_040), "m.py\u{131}".as_bytes().to_vec()].concat();
        let sources: Vec<&[u8]> = vec![long.as_slice(); 100];
        let mut by_last: BTreeMap<&[u8], Vec<u32>> = BTreeMap::new();
        let before = crate::config::FOLDED.with(std::cell::Cell::get);
        for (i, source) in sources.iter().enumerate() {
            let last = module_last(source).expect("the dotless i makes it `.pyi`");
            by_last
                .entry(last)
                .or_default()
                .push(u32::try_from(i).expect("small"));
        }
        // The check of `module_last` does fold: the counter works.
        assert!(crate::config::FOLDED.with(std::cell::Cell::get) > before);
        let mut matcher = Matcher {
            by_last,
            sources: &sources,
            full: vec![false; 100],
            seen: vec![0; 100],
            work: 0,
            cap: usize::MAX,
        };
        let mut names: Vec<Vec<u8>> = (0..1_000).map(|i| format!("a{i}.m").into_bytes()).collect();
        names.push(b"d.m".to_vec());
        let before = crate::config::FOLDED.with(std::cell::Cell::get);
        let hit = matcher.reach(names, 1).expect("under the cap");
        assert_eq!(
            crate::config::FOLDED.with(std::cell::Cell::get),
            before,
            "the matcher folded the path of a source it tried"
        );
        // And the answer is right: `d.m` reaches every source, the others none.
        assert_eq!(hit, (0..100).collect::<Vec<u32>>());
    }

    /// G1, end to end: a source whose extension is folded (`.py` and a dotless i)
    /// is a Python module, and a test that imports it links it.
    #[test]
    fn a_source_with_a_folded_extension_is_linked_by_the_test_that_imports_it() {
        let base: Vec<(&[u8], TreeEnt)> = vec![
            ("pkg/m.py\u{131}".as_bytes(), f(PY_OLD)),
            (b"tests/test_x.py", f("import pkg.m\n")),
        ];
        let s = tree_scenario(&base, &[("pkg/m.py\u{131}".as_bytes(), Some(f(PY_NEW)))]);
        let m = model(&s, &Options::default());
        assert_eq!(test_nodes(&m), ["tests/test_x.py"]);
        assert_eq!(cov(&m, "pkg/m.py\u{131}").links, 1);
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

    /// A file entry that names a tree is a lying entry: its header says it is no
    /// blob, so it is never read, and the files say `bad_object`. The honest test
    /// next to it still links.
    #[test]
    fn a_file_entry_that_names_a_tree_says_bad_object() {
        let s = review_testkit::test_links_py_lying_test(
            PY_OLD.as_bytes(),
            PY_NEW.as_bytes(),
            b"import pkg.m\n",
        );
        let (m, reads) = reads_of(&s, &Options::default());
        assert_eq!(reads, 1, "only the honest test is read");
        assert_eq!(test_nodes(&m), ["tests/test_y.py"]);
        assert_eq!(incomplete(&m, "pkg/m.py"), ["bad_object"]);
    }

    /// 2,000 changed modules with one name, and 100 test files that each import
    /// that name: every test reaches every module, and every module keeps 16 and
    /// says so. Modules that are full leave the index, so the work is not
    /// 100 x 2,000 tries; each test blob is read once.
    #[test]
    fn many_modules_with_one_name_and_many_tests_stay_bounded() {
        let dirs: Vec<String> = (0..2_000).map(|i| format!("d{i:04}/m.py")).collect();
        let tests: Vec<String> = (0..100).map(|i| format!("tests/test_{i:03}.py")).collect();
        let bodies: Vec<String> = (0..100).map(|i| format!("import m\n# {i}\n")).collect();
        let mut base: Vec<(&str, TreeEnt)> = dirs.iter().map(|p| (p.as_str(), f(PY_OLD))).collect();
        base.extend(tests.iter().zip(&bodies).map(|(p, b)| (p.as_str(), f(b))));
        let head: Vec<(&str, Option<TreeEnt>)> =
            dirs.iter().map(|p| (p.as_str(), Some(f(PY_NEW)))).collect();
        let base: Vec<(&[u8], TreeEnt)> = base.iter().map(|(p, e)| (p.as_bytes(), *e)).collect();
        let head: Vec<(&[u8], Option<TreeEnt>)> =
            head.iter().map(|(p, e)| (p.as_bytes(), *e)).collect();
        let s = tree_scenario(&base, &head);
        // Measured: a few seconds in a debug build; the limit is far above.
        // The matching is held to 150,000 units: with the full modules dropped it
        // takes about 75,000 (17 tests try 2,000 modules at 2 units, and the
        // 18th drops them); trying every module for every test takes 400,000.
        let (m, reads) = with_timeout(Duration::from_secs(600), "2,000 modules", move || {
            MATCH_WORK.with(|c| c.set(150_000));
            reads_of(&s, &Options::default())
        });
        assert_eq!(reads, 100);
        for p in &dirs {
            assert_eq!(cov(&m, p).links, 16, "{p}");
            assert_eq!(incomplete(&m, p), ["tests_truncated"], "{p}");
        }
        assert_eq!(
            test_nodes(&m).len(),
            16,
            "the first 16 by path, for every module"
        );
    }
}
