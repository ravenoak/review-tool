//! The scan of unchanged files for `uses` (R79, ADR 0025).
//!
//! RED stubs: `prefilter` finds nothing and `scan_unchanged` reads nothing, so
//! every test of the scan fails until the next commit.
use std::rc::Rc;

use super::governs::FilePaths;
use super::language::Language;
use super::symbols::Symbols;
use super::uses::Names;
use crate::Options;
use crate::parse::Parsers;
use crate::repo::Repo;

#[cfg(test)]
thread_local! {
    /// How many directories (tree objects) the scan listed on this thread.
    pub(crate) static LISTINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many blobs the scan read on this thread (a header read is not one).
    pub(crate) static BLOB_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many parses the scan made on this thread.
    pub(crate) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many prefilters the scan ran on this thread.
    pub(crate) static PREFILTERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The directory-entry total a test runs the scan with, in place of
    /// `MAX_SCAN_ENTRIES_TOTAL`.
    pub(crate) static SCAN_ENTRIES_TOTAL: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_SCAN_ENTRIES_TOTAL) };
}

/// The most directory entries the scan lists in one model (R79).
pub(crate) const MAX_SCAN_ENTRIES_TOTAL: usize = 1_048_576;

/// The counters of the model the scan spends from: the parse parsers and the
/// charge against `max_total_parse_bytes`, and the identifier records against
/// `max_index_records` (R56, R75).
pub(crate) struct Meters<'a> {
    pub parsers: &'a mut Parsers,
    pub parse_used: &'a mut u64,
    pub parse_spent: &'a mut bool,
    pub idents_used: &'a mut usize,
}

/// An unchanged file that was read, had a name of N in it and parsed clean.
pub(crate) struct ScanFile {
    pub path: Vec<u8>,
    pub lang: Language,
    pub symbols: Rc<Symbols>,
    pub src: Rc<Vec<u8>>,
}

/// What the scan found: the files, in path order, and the `graph.incomplete`
/// codes of the scan.
#[derive(Default)]
pub(crate) struct ScanOut {
    pub files: Vec<ScanFile>,
    pub incomplete: Vec<&'static str>,
}

/// The number of tokens of `src` that name something in N (R79).
pub(crate) fn prefilter(_src: &[u8], _names: &Names) -> u32 {
    0
}

/// The unchanged files of the directories of the changed files, at the head.
pub(crate) fn scan_unchanged(
    _repo: &Repo,
    _head: gix::ObjectId,
    _paths: &[FilePaths<'_>],
    _names: &Names,
    _opts: &Options,
    _meters: &mut Meters<'_>,
) -> ScanOut {
    ScanOut::default()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use review_testkit::{
        RepoBuilder, SIBLINGS_CHANGED, Scenario, TreeEnt, lying_siblings, siblings_in_order,
        tree_scenario, wide_siblings, with_timeout,
    };

    use super::*;
    use crate::model::Model;
    use crate::model::facts::walk_cap;
    use crate::model::graph::{DocState, Edge, EdgeKind, Node, NodeKind, Provenance, SpanSide};
    use crate::model::symbols::{SymKind, collect};
    use crate::parse::{Limits, Verdict};
    use crate::{build_model, check_conservation, escape_text};

    const OLD: &str = "pub fn tgt() -> u8 {\n    1\n}\n";
    const NEW: &str = "pub fn tgt() -> u8 {\n    2\n}\n";
    const CALLER: &str = "pub fn user() {\n    let _ = tgt();\n}\n";

    fn names_of(list: &[&str]) -> Names {
        Names::new(list.iter().map(|s| s.as_bytes()))
    }

    fn hits(src: &str, names: &[&str]) -> u32 {
        prefilter(src.as_bytes(), &names_of(names))
    }

    // ---- the prefilter ----

    #[test]
    fn prefilter_table() {
        // A call, a definition and a mention are each a hit.
        assert_eq!(hits("fn a() { tgt(); }\n", &["tgt"]), 1);
        assert_eq!(hits("fn tgt() {}\n", &["tgt"]), 1);
        // Every token counts, and the count is the number of tokens.
        assert_eq!(hits("tgt tgt\ntgt", &["tgt"]), 3);
        assert_eq!(hits("a b a", &["a", "b"]), 3);
        // At the first and the last byte of the file, with no delimiter.
        assert_eq!(hits("tgt", &["tgt"]), 1);
        // A name inside a longer identifier is not a hit.
        for src in ["mytgt()", "tgt_x()", "tgt2()", "_tgt()", "Tgt()", "tgtx"] {
            assert_eq!(hits(src, &["tgt"]), 0, "{src}");
        }
        // A raw identifier: the name is what follows `r#`.
        assert_eq!(hits("fn r#match() {}\n", &["match"]), 1);
        // A comment, a string and an f-string are hits too: they cost time only.
        assert_eq!(hits("// tgt\n", &["tgt"]), 1);
        assert_eq!(hits("S = \"tgt\"\n", &["tgt"]), 1);
        assert_eq!(hits("x = f\"{tgt}\"\n", &["tgt"]), 1);
        assert_eq!(hits("__all__ = ['tgt']\n", &["tgt"]), 1);
        // A non-ASCII name is searched as bytes, and is exact: not inside an
        // ASCII identifier, but next to a character that is no identifier.
        assert_eq!(hits("fn caf\u{e9}() {}\n", &["caf\u{e9}"]), 1);
        assert_eq!(hits("\u{540d}\u{524d}()", &["\u{540d}\u{524d}"]), 1);
        assert_eq!(hits("caf\u{2192}x \u{2192}caf\u{e9}", &["caf\u{e9}"]), 1);
        assert_eq!(hits("fn cafe() {}\n", &["caf\u{e9}"]), 0);
        assert_eq!(hits("fn xcaf\u{e9}() {}\n", &["caf\u{e9}"]), 0);
        // NFC against NFD is a miss both ways.
        let (nfc, nfd) = ("caf\u{e9}", "cafe\u{301}");
        assert_eq!(hits(&format!("fn {nfd}() {{}}\n"), &[nfc]), 0);
        assert_eq!(hits(&format!("fn {nfc}() {{}}\n"), &[nfd]), 0);
        assert_eq!(hits(&format!("fn {nfc}() {{}}\n"), &[nfc]), 1);
        // ASCII and non-ASCII names together.
        assert_eq!(hits("a caf\u{e9} a", &["a", "caf\u{e9}"]), 3);
        // An empty N and an empty file have no hit.
        assert_eq!(hits("fn tgt() {}\n", &[]), 0);
        assert_eq!(hits("", &["tgt"]), 0);
        // The longest name, 256 bytes, and a run one byte longer.
        let long = "n".repeat(256);
        assert_eq!(hits(&format!("{long}()"), &[&long]), 1);
        assert_eq!(hits(&format!("{long}n()"), &[&long]), 0);
        // Bytes that are not UTF-8 never panic.
        assert_eq!(
            prefilter(b"\xff\xfe tgt \xc3", &names_of(&["tgt", "caf\u{e9}"])),
            1
        );
    }

    /// The work of the non-ASCII search has a bound that does not depend on the
    /// bytes: a file that is a long run of one character and names that share
    /// its prefix finishes at once and still answers `1` or more.
    #[test]
    fn a_hostile_run_of_non_ascii_bytes_is_bounded_and_never_a_miss() {
        let unit = "\u{e9}";
        let names: Vec<String> = (1..=120).map(|k| unit.repeat(k) + "x").collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let n = names_of(&refs);
        let src = unit.repeat(500_000);
        let got = with_timeout(Duration::from_secs(60), "hostile prefilter", move || {
            prefilter(src.as_bytes(), &n)
        });
        // No name occurs, but the bound ran out: a hit is the safe answer.
        assert!(got >= 1);
    }

    /// A small deterministic generator: no clock and no dependency.
    struct Xorshift(u64);

    impl Xorshift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % n as u64).unwrap_or(0)
        }
    }

    const RUST_FRAGMENTS: [&str; 16] = [
        "fn {n}() {}\n",
        "fn user() { {n}(); }\n",
        "fn user() { let _ = {n}; }\n",
        "struct {n};\n",
        "fn user(x: {n}) {}\n",
        "// {n}\n",
        "const S: &str = \"{n}\";\n",
        "fn user() { m::{n}(); }\n",
        "fn user() { x.{n}(); }\n",
        "use m::{n};\n",
        "macro_rules! {n} { () => {} }\n",
        "fn user() { {n}!(); }\n",
        "fn user() { println!(\"{{n}}\"); }\n",
        "impl {n} { fn m(&self) {} }\n",
        "fn user<'a>(x: &'a {n}) -> Vec<{n}> { Vec::new() }\n",
        "fn user() { let {n} = 1; let _ = {n}; }\n",
    ];

    const PYTHON_FRAGMENTS: [&str; 14] = [
        "def {n}():\n    pass\n",
        "def user():\n    {n}()\n",
        "def user():\n    return x.{n}\n",
        "class {n}:\n    pass\n",
        "from m import {n}\n",
        "# {n}\n",
        "S = \"{n}\"\n",
        "@{n}\ndef user():\n    pass\n",
        "def user():\n    return f\"{{n}}\"\n",
        "def user({n}=1):\n    return {n}\n",
        "class C({n}):\n    def m(self):\n        {n}.x = 1\n",
        "__all__ = ['{n}']\n",
        "def user():\n    {n} = 1\n    return {n}\n",
        "import {n}\n",
    ];

    /// Every identifier the walk records in a generated file is a hit of the
    /// prefilter run with that name alone, so a file the prefilter drops has no
    /// occurrence of any name (R79).
    #[test]
    fn prefilter_never_loses_a_walk_hit() {
        let pool = [
            "tgt",
            "a",
            "_x",
            "Tgt9",
            "caf\u{e9}",
            "\u{540d}\u{524d}",
            "r#match",
            "\u{f1}and\u{fa}",
            "user",
            "m",
        ];
        let mut rng = Xorshift(0x9e37_79b9_7f4a_7c15);
        let (mut checked_files, mut checked_names) = (0usize, 0usize);
        for round in 0..400 {
            let lang = if round % 2 == 0 {
                Language::Rust
            } else {
                Language::Python
            };
            let table: &[&str] = match lang {
                Language::Rust => &RUST_FRAGMENTS,
                Language::Python => &PYTHON_FRAGMENTS,
            };
            let mut src = String::new();
            for _ in 0..1 + rng.below(6) {
                let name = pool[rng.below(pool.len())];
                // A raw identifier is Rust only.
                let name = if lang == Language::Python && name == "r#match" {
                    "match_"
                } else {
                    name
                };
                src.push_str(&table[rng.below(table.len())].replace("{n}", name));
            }
            let mut parsers = Parsers::new();
            let (verdict, _, got) =
                parsers.parse_with(lang, src.as_bytes(), Limits::DEFAULT, |t| {
                    collect(lang, t, src.as_bytes(), walk_cap(src.len()), usize::MAX)
                });
            if verdict != Verdict::Clean {
                continue;
            }
            let Some((symbols, _)) = got.flatten() else {
                continue;
            };
            checked_files += 1;
            let mut seen: Vec<&[u8]> = Vec::new();
            for i in &symbols.idents {
                let end = i.start as usize + usize::from(i.len);
                seen.push(&src.as_bytes()[i.start as usize..end]);
            }
            for d in &symbols.defs {
                seen.push(&src.as_bytes()[d.name.start as usize..d.name.end as usize]);
            }
            seen.sort_unstable();
            seen.dedup();
            for name in seen {
                checked_names += 1;
                let n = Names::new([name]);
                assert!(
                    prefilter(src.as_bytes(), &n) >= 1,
                    "{lang:?}: the walk found {:?} in\n{src}",
                    String::from_utf8_lossy(name)
                );
            }
        }
        assert!(checked_files > 250, "{checked_files} clean files");
        assert!(checked_names > 1_000, "{checked_names} names");
    }

    // ---- fixtures ----

    /// `src/lib.rs` changes from `OLD` to `NEW`; the other files are the same in
    /// both commits.
    fn repo_of(unchanged: &[(&str, &str)]) -> Scenario {
        let mut repo = RepoBuilder::new();
        repo.write("src/lib.rs", OLD.as_bytes());
        for (path, text) in unchanged {
            repo.write(path, text.as_bytes());
        }
        let base = repo.commit("base");
        repo.write("src/lib.rs", NEW.as_bytes());
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    fn reset() {
        LISTINGS.with(|c| c.set(0));
        BLOB_READS.with(|c| c.set(0));
        PARSES.with(|c| c.set(0));
        PREFILTERS.with(|c| c.set(0));
    }

    fn counts() -> (usize, usize, usize, usize) {
        (
            LISTINGS.with(|c| c.get()),
            BLOB_READS.with(|c| c.get()),
            PARSES.with(|c| c.get()),
            PREFILTERS.with(|c| c.get()),
        )
    }

    fn build(s: &Scenario, opts: &Options) -> Model {
        build_model(s.repo.path(), &s.base, &s.head, None, opts)
            .unwrap_or_else(|e| panic!("build_model: {e}"))
    }

    /// The model passes `check`: the independent checks and the recompute.
    fn checked(s: &Scenario, opts: &Options) -> Model {
        let m = build(s, opts);
        check_conservation(s.repo.path(), &m, opts)
            .unwrap_or_else(|e| panic!("check_conservation: {e}"));
        m
    }

    fn affected(m: &Model) -> Vec<&Node> {
        m.nodes
            .iter()
            .filter(|n| n.kind == NodeKind::AffectedSymbol)
            .collect()
    }

    fn uses(m: &Model) -> Vec<&Edge> {
        m.edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Uses)
            .collect()
    }

    fn incomplete(m: &Model, code: &str) -> bool {
        m.graph.incomplete.iter().any(|c| c == code)
    }

    /// The paths of the affected nodes, sorted.
    fn affected_paths(m: &Model) -> Vec<&str> {
        let mut v: Vec<&str> = affected(m).iter().map(|n| n.path.as_str()).collect();
        v.sort_unstable();
        v
    }

    // ---- the engine ----

    #[test]
    fn an_unchanged_file_that_uses_a_changed_name_gets_an_affected_node_and_a_uses_edge() {
        // `notes.txt` and `main.go` hold the name and are never read: the
        // language is by path.
        let s = repo_of(&[
            ("src/caller.rs", CALLER),
            ("src/notes.txt", "tgt\n"),
            ("src/main.go", "func tgt() {}\n"),
        ]);
        reset();
        let m = checked(&s, &Options::default());
        let nodes = affected(&m);
        assert_eq!(nodes.len(), 1, "{nodes:?}");
        let n = nodes[0];
        assert_eq!(n.path, "src/caller.rs");
        assert_eq!(n.path_bytes_hex, "7372632f63616c6c65722e7273");
        assert_eq!(n.state, DocState::Unchanged);
        let sym = n.symbol.as_ref().expect("fields");
        assert_eq!(sym.name, "user");
        assert_eq!(sym.symbol_kind, SymKind::Function);
        assert_eq!(sym.side, SpanSide::New);
        assert_eq!((sym.start, sym.len), (0, 3));
        let edges = uses(&m);
        assert_eq!(edges.len(), 1);
        let e = edges[0];
        assert_eq!(e.from, n.id);
        assert_eq!(e.provenance, Provenance::Approximate);
        let target = m
            .nodes
            .iter()
            .find(|x| x.id == e.to)
            .and_then(|x| x.symbol.as_ref())
            .expect("the target is a changed symbol");
        assert_eq!(target.name, "tgt");
        // The changed file is not an unchanged candidate: one blob was read.
        let (listings, reads, parses, _) = counts();
        assert_eq!((reads, parses), (1, 1));
        assert!(listings >= 1);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    #[test]
    fn an_unchanged_file_has_no_evidence_span_and_a_larger_total() {
        let many = "pub fn user() {\n    tgt();\n    tgt();\n    tgt();\n}\n";
        let s = repo_of(&[("src/caller.rs", many)]);
        let m = checked(&s, &Options::default());
        let edges = uses(&m);
        assert_eq!(edges.len(), 1);
        assert!(edges[0].evidence.is_empty());
        assert_eq!(edges[0].evidence_total, 3);
        // 40 sites: the total stays exact and there is still no span.
        let body: String = (0..40).map(|_| "    tgt();\n").collect();
        let s = repo_of(&[("src/caller.rs", &format!("pub fn user() {{\n{body}}}\n"))]);
        let m = checked(&s, &Options::default());
        assert_eq!(uses(&m)[0].evidence_total, 40);
        assert!(uses(&m)[0].evidence.is_empty());
    }

    #[test]
    fn a_file_over_max_blob_bytes_is_never_read() {
        let big = format!("// {}\n{CALLER}", "x".repeat(400));
        let s = repo_of(&[("src/big.rs", &big), ("src/caller.rs", CALLER)]);
        let opts = Options {
            max_blob_bytes: 300,
            ..Options::default()
        };
        reset();
        let m = checked(&s, &opts);
        let (_, reads, parses, _) = counts();
        // Only the small caller was read: the header of `big.rs` said no.
        assert_eq!((reads, parses), (1, 1));
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
        assert!(incomplete(&m, "uses_bytes"));
        // With a roomy cap both are read.
        reset();
        let m = checked(&s, &Options::default());
        assert_eq!(counts().1, 2);
        assert_eq!(affected_paths(&m), ["src/big.rs", "src/caller.rs"]);
        assert!(!incomplete(&m, "uses_bytes"));
    }

    #[test]
    fn a_symlink_and_a_submodule_named_x_rs_are_skipped() {
        let s = tree_scenario(
            &[
                (b"src/lib.rs", TreeEnt::File(OLD.as_bytes())),
                (b"src/caller.rs", TreeEnt::File(CALLER.as_bytes())),
                (b"src/x.rs", TreeEnt::Symlink("caller.rs")),
                (b"src/y.rs", TreeEnt::Gitlink),
                (b"src/z.py", TreeEnt::Symlink("tgt")),
            ],
            &[(b"src/lib.rs", Some(TreeEnt::File(NEW.as_bytes())))],
        );
        reset();
        let m = checked(&s, &Options::default());
        let (_, reads, parses, _) = counts();
        assert_eq!((reads, parses), (1, 1), "only caller.rs is a regular blob");
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    #[test]
    fn a_file_without_a_name_is_read_but_never_parsed() {
        let s = repo_of(&[
            ("src/quiet.rs", "pub fn quiet() {}\n"),
            ("src/quieter.py", "def quieter():\n    pass\n"),
            ("src/caller.rs", CALLER),
        ]);
        reset();
        let m = checked(&s, &Options::default());
        let (_, reads, parses, prefilters) = counts();
        assert_eq!(reads, 3);
        assert_eq!(prefilters, 3);
        assert_eq!(parses, 1, "the two files with no hit are not parsed");
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
    }

    #[test]
    fn an_empty_n_lists_and_reads_nothing() {
        // A comment edit changes no symbol: N is empty.
        let mut repo = RepoBuilder::new();
        repo.write("src/lib.rs", b"pub fn user() {\n    tgt();\n}\n// one\n");
        repo.write("src/caller.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.write("src/lib.rs", b"pub fn user() {\n    tgt();\n}\n// two\n");
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        reset();
        let m = checked(&s, &Options::default());
        assert!(m.nodes.is_empty());
        assert_eq!(counts(), (0, 0, 0, 0));
    }

    #[test]
    fn a_second_definition_in_an_unchanged_file_makes_the_edge_inferred() {
        // `other.rs` defines `tgt` too, so the name is not unique (R78).
        let s = repo_of(&[
            ("src/caller.rs", CALLER),
            ("src/other.rs", "pub fn tgt() -> u8 {\n    9\n}\n"),
        ]);
        let m = checked(&s, &Options::default());
        let e = uses(&m);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].provenance, Provenance::Inferred);
        // The definition is no use: `other.rs` has no edge and no node.
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
        // Without it the edge is approximate.
        let m = checked(&repo_of(&[("src/caller.rs", CALLER)]), &Options::default());
        assert_eq!(uses(&m)[0].provenance, Provenance::Approximate);
    }

    #[test]
    fn a_name_defined_in_30_unchanged_files_is_inferred() {
        let defs: Vec<(String, String)> = (0..30)
            .map(|i| (format!("src/d{i:02}.rs"), "pub fn tgt() {}\n".to_owned()))
            .collect();
        let mut files: Vec<(&str, &str)> =
            defs.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
        files.push(("src/caller.rs", CALLER));
        let m = checked(&repo_of(&files), &Options::default());
        let e = uses(&m);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].provenance, Provenance::Inferred);
    }

    #[test]
    fn a_blob_at_three_paths_is_read_once_and_makes_a_node_for_each_path() {
        let s = repo_of(&[
            ("src/a.rs", CALLER),
            ("src/b.rs", CALLER),
            ("src/c.rs", CALLER),
        ]);
        reset();
        let m = checked(&s, &Options::default());
        let (_, reads, parses, prefilters) = counts();
        assert_eq!((reads, parses, prefilters), (1, 1, 1));
        assert_eq!(affected_paths(&m), ["src/a.rs", "src/b.rs", "src/c.rs"]);
        assert_eq!(uses(&m).len(), 3);
        let ids: std::collections::BTreeSet<&str> =
            affected(&m).iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids.len(), 3, "the path is in the id");
    }

    #[test]
    fn the_same_blob_at_5000_paths_is_parsed_once() {
        let s = wide_siblings(5_000, OLD.as_bytes(), NEW.as_bytes(), CALLER.as_bytes());
        let opts = Options {
            max_graph_read_files: 6_000,
            ..Options::default()
        };
        let (reads, parses, prefilters, kept, flagged) =
            with_timeout(Duration::from_secs(120), "5,000 paths", move || {
                reset();
                let m = build(&s, &opts);
                let (_, reads, parses, prefilters) = counts();
                (
                    reads,
                    parses,
                    prefilters,
                    affected(&m).len(),
                    incomplete(&m, "uses_edges_per_node"),
                )
            });
        assert_eq!((reads, parses, prefilters), (1, 1, 1));
        // 5,000 callers of one target: 64 edges can enter a node.
        assert_eq!(kept, 64);
        assert!(flagged);
    }

    #[test]
    fn a_directory_of_100000_hits_stops_at_the_caps() {
        // 100,000 entries of one blob that hits: the directory is cut at
        // 65,536 entries, the files at 1,024.
        let s = wide_siblings(100_000, OLD.as_bytes(), NEW.as_bytes(), CALLER.as_bytes());
        // Measured: a few seconds in a debug build; the limit is 5 times that.
        let (m, counts) = with_timeout(Duration::from_secs(300), "100,000 hits", move || {
            reset();
            let m = build(&s, &Options::default());
            (m, counts())
        });
        assert!(incomplete(&m, "dir_entries"));
        assert!(incomplete(&m, "uses_files"));
        let (_, reads, parses, _) = counts;
        assert_eq!((reads, parses), (1, 1), "one blob: read and parsed once");
        // The first 1,024 paths in order: f000000 to f001023.
        let kept = affected_paths(&m);
        assert!(kept.len() <= 64 && !kept.is_empty());
        assert!(kept.iter().all(|p| *p < "src/f001024.rs"), "{kept:?}");
    }

    #[test]
    fn the_same_directory_is_listed_once_for_many_changed_files() {
        let mut repo = RepoBuilder::new();
        for i in 0..1_000 {
            repo.write(
                format!("src/c{i:04}.rs"),
                format!("pub fn t{i}() -> u8 {{\n    1\n}}\n").as_bytes(),
            );
        }
        repo.write("src/caller.rs", b"pub fn user() {\n    t7();\n}\n");
        let base = repo.commit("base");
        for i in 0..1_000 {
            repo.write(
                format!("src/c{i:04}.rs"),
                format!("pub fn t{i}() -> u8 {{\n    2\n}}\n").as_bytes(),
            );
        }
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        reset();
        let m = checked(&s, &Options::default());
        let (listings, reads, _, _) = counts();
        // The root, to find `src`, and `src` itself, once for 1,000 files.
        assert_eq!(listings, 2);
        assert_eq!(reads, 1, "the 1,000 changed files are not candidates");
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
    }

    #[test]
    fn output_is_identical_across_two_runs_and_two_orders_of_tree_entries() {
        let files: [(&str, &[u8]); 5] = [
            ("caller.rs", CALLER.as_bytes()),
            ("also.py", b"def user():\n    tgt()\n"),
            ("other.rs", b"pub fn tgt() {}\n"),
            ("quiet.rs", b"pub fn quiet() {}\n"),
            ("a_user.rs", b"pub fn a_user() { tgt(); }\n"),
        ];
        let json = |reversed: bool| {
            let s = siblings_in_order(&files, OLD.as_bytes(), NEW.as_bytes(), reversed);
            let m = checked(&s, &Options::default());
            serde_json::to_string(&(&m.nodes, &m.edges, &m.graph)).expect("serializes")
        };
        let (sorted, again, unsorted) = (json(false), json(false), json(true));
        assert_eq!(sorted, again, "two runs");
        assert_eq!(sorted, unsorted, "two orders of the entries of one tree");
        assert!(sorted.contains("affected_symbol"));
    }

    #[test]
    fn non_utf8_and_control_character_paths_are_escaped_in_the_affected_node() {
        let names: [&[u8]; 3] = [
            b"src/caf\xe9\xff.rs",
            b"src/c\x1b[31m\n\x07.rs",
            "src/bidi\u{202e}x.rs".as_bytes(),
        ];
        let base: Vec<(&[u8], TreeEnt)> =
            std::iter::once((&b"src/lib.rs"[..], TreeEnt::File(OLD.as_bytes())))
                .chain(names.iter().map(|n| (*n, TreeEnt::File(CALLER.as_bytes()))))
                .collect();
        let s = tree_scenario(
            &base,
            &[(b"src/lib.rs", Some(TreeEnt::File(NEW.as_bytes())))],
        );
        let m = checked(&s, &Options::default());
        let nodes = affected(&m);
        assert_eq!(nodes.len(), 3);
        for raw in names {
            let n = nodes
                .iter()
                .find(|n| n.path_bytes_hex == super::super::graph::hex(raw))
                .unwrap_or_else(|| panic!("no node for {raw:?}"));
            assert_eq!(n.path, escape_text(raw));
            assert!(
                n.path.chars().all(|c| !c.is_control() && c != '\u{202e}'),
                "{:?}",
                n.path
            );
        }
        let json = serde_json::to_string(&m).expect("serializes");
        assert!(!json.contains('\u{1b}') && !json.contains('\u{202e}'));
    }

    #[test]
    fn a_lying_or_corrupt_entry_degrades_with_bad_object_and_never_blocks() {
        let s = lying_siblings(OLD.as_bytes(), NEW.as_bytes(), CALLER.as_bytes());
        let m = checked(&s, &Options::default());
        assert!(incomplete(&m, "bad_object"), "{:?}", m.graph.incomplete);
        // The good caller still has its edge.
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
        assert_eq!(uses(&m).len(), 1);
    }

    #[test]
    fn a_file_with_a_syntax_error_is_unparsed_and_the_rest_goes_on() {
        let s = repo_of(&[
            ("src/broken.rs", "pub fn broken( {\n    tgt();\n"),
            ("src/caller.rs", CALLER),
        ]);
        let m = checked(&s, &Options::default());
        assert!(incomplete(&m, "uses_unparsed"));
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
    }

    #[test]
    fn a_path_1000_levels_deep_has_its_siblings_scanned() {
        let dir = "d/".repeat(1_000);
        let lib = format!("{dir}lib.rs");
        let caller = format!("{dir}caller.rs");
        let s = tree_scenario(
            &[
                (lib.as_bytes(), TreeEnt::File(OLD.as_bytes())),
                (caller.as_bytes(), TreeEnt::File(CALLER.as_bytes())),
            ],
            &[(lib.as_bytes(), Some(TreeEnt::File(NEW.as_bytes())))],
        );
        let m = with_timeout(Duration::from_secs(120), "deep path", move || {
            checked(&s, &Options::default())
        });
        assert_eq!(affected_paths(&m), [caller.as_str()]);
    }

    #[test]
    fn every_directory_of_a_changed_file_is_scanned_and_only_those() {
        // `a/` and `b/c/` hold changed files; `b/` and `z/` do not.
        let mut repo = RepoBuilder::new();
        repo.write("a/lib.rs", OLD.as_bytes());
        repo.write("a/caller.rs", CALLER.as_bytes());
        repo.write("b/c/lib.rs", b"pub fn other() {}\n");
        repo.write("b/c/caller.rs", CALLER.as_bytes());
        repo.write("b/near.rs", CALLER.as_bytes());
        repo.write("z/far.rs", CALLER.as_bytes());
        repo.write("top.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.write("a/lib.rs", NEW.as_bytes());
        repo.write("b/c/lib.rs", b"pub fn other() { 1; }\n");
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let m = checked(&s, &Options::default());
        assert_eq!(affected_paths(&m), ["a/caller.rs", "b/c/caller.rs"]);
    }

    // ---- the budgets, with the scan called directly ----

    struct Run {
        out: ScanOut,
        parse_used: u64,
        parse_spent: bool,
        idents_used: usize,
    }

    fn scan(
        s: &Scenario,
        changed: &[&str],
        names: &[&str],
        opts: &Options,
        before: (u64, bool, usize),
    ) -> Run {
        let repo = Repo::open(s.repo.path()).expect("opens");
        let head = repo.resolve_commit(&s.head).expect("head");
        let paths: Vec<FilePaths<'_>> = changed
            .iter()
            .map(|p| (Some(p.as_bytes()), Some(p.as_bytes())))
            .collect();
        let mut parsers = Parsers::new();
        let (mut parse_used, mut parse_spent, mut idents_used) = before;
        let out = scan_unchanged(
            &repo,
            head,
            &paths,
            &names_of(names),
            opts,
            &mut Meters {
                parsers: &mut parsers,
                parse_used: &mut parse_used,
                parse_spent: &mut parse_spent,
                idents_used: &mut idents_used,
            },
        );
        Run {
            out,
            parse_used,
            parse_spent,
            idents_used,
        }
    }

    fn paths_of(r: &Run) -> Vec<String> {
        r.out
            .files
            .iter()
            .map(|f| String::from_utf8_lossy(&f.path).into_owned())
            .collect()
    }

    const FRESH: (u64, bool, usize) = (0, false, 0);

    fn five_callers() -> Scenario {
        repo_of(&[
            ("src/e.rs", CALLER),
            ("src/b.rs", CALLER),
            ("src/d.rs", CALLER),
            ("src/a.rs", CALLER),
            ("src/c.rs", CALLER),
        ])
    }

    #[test]
    fn the_read_file_cap_sets_uses_files() {
        let s = five_callers();
        let cap = |n| Options {
            max_graph_read_files: n,
            ..Options::default()
        };
        reset();
        let r = scan(&s, &[SIBLINGS_CHANGED], &["tgt"], &cap(2), FRESH);
        // The first two in path order, and the cut is said.
        assert_eq!(paths_of(&r), ["src/a.rs", "src/b.rs"]);
        assert_eq!(r.out.incomplete, ["uses_files"]);
        assert_eq!(counts().1, 2, "the third is never read");
        // At the cap exactly nothing is cut: lib.rs is a changed path, so five
        // candidates remain.
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &cap(5), FRESH);
        assert_eq!(paths_of(&r).len(), 5);
        assert!(r.out.incomplete.is_empty(), "{:?}", r.out.incomplete);
        // No file at all.
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &cap(0), FRESH);
        assert!(r.out.files.is_empty());
        assert_eq!(r.out.incomplete, ["uses_files"]);
        assert_eq!(counts().1, 0);
    }

    #[test]
    fn the_read_byte_cap_sets_uses_bytes() {
        let s = five_callers();
        let size = CALLER.len() as u64;
        let cap = |bytes| Options {
            max_graph_read_bytes: bytes,
            ..Options::default()
        };
        // Room for two files and a byte short of the third.
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &cap(3 * size - 1), FRESH);
        assert_eq!(paths_of(&r), ["src/a.rs", "src/b.rs"]);
        assert_eq!(r.out.incomplete, ["uses_bytes"]);
        assert_eq!(counts().1, 2);
        // Exactly the bytes of all five: no cut.
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &cap(5 * size), FRESH);
        assert_eq!(paths_of(&r).len(), 5);
        assert!(r.out.incomplete.is_empty());
        // The bytes of a blob at many paths count once.
        let same = repo_of(&[
            ("src/a.rs", CALLER),
            ("src/b.rs", CALLER),
            ("src/c.rs", CALLER),
        ]);
        let r = scan(&same, &["src/lib.rs"], &["tgt"], &cap(size), FRESH);
        assert_eq!(paths_of(&r).len(), 3);
        assert!(r.out.incomplete.is_empty(), "{:?}", r.out.incomplete);
    }

    /// `a_sparse.rs` is long and holds one hit; `b_dense.rs` is short and all
    /// hits. A budget that fits only the dense file keeps it if the files are
    /// parsed by hit density, and loses it if they go in path order, where the
    /// sparse file is first and ends the budget.
    #[test]
    fn the_parse_budget_sets_uses_parse_budget_and_the_order_is_hit_density() {
        let filler: String = (0..120).map(|i| format!("// filler line {i}\n")).collect();
        let sparse = format!("{filler}pub fn sparse() {{\n    tgt();\n}}\n");
        let dense = "pub fn dense() {\n    tgt(); tgt(); tgt(); tgt();\n}\n";
        let s = repo_of(&[("src/a_sparse.rs", &sparse), ("src/b_dense.rs", dense)]);
        let opts = Options {
            max_total_parse_bytes: 600,
            ..Options::default()
        };
        assert!(sparse.len() > 600);
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &opts, FRESH);
        assert_eq!(paths_of(&r), ["src/b_dense.rs"]);
        assert_eq!(r.out.incomplete, ["uses_parse_budget"]);
        assert_eq!(counts().2, 1, "the sparse file is never parsed");
        // The dense file was charged at least its length, and the budget is
        // spent by the sparse file that did not fit.
        assert!(r.parse_used >= dense.len() as u64);
        assert!(r.parse_spent);
        // With a roomy budget both are parsed, in path order in the output.
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &Options::default(), FRESH);
        assert_eq!(paths_of(&r), ["src/a_sparse.rs", "src/b_dense.rs"]);
        assert!(r.out.incomplete.is_empty());
    }

    #[test]
    fn a_spent_parse_budget_refuses_every_hit_file_without_a_parse() {
        let s = five_callers();
        reset();
        let r = scan(
            &s,
            &["src/lib.rs"],
            &["tgt"],
            &Options::default(),
            (0, true, 0),
        );
        assert!(r.out.files.is_empty());
        assert_eq!(r.out.incomplete, ["uses_parse_budget"]);
        assert_eq!(counts().2, 0);
        // The budget is the model's: what the changed files spent is gone.
        let opts = Options {
            max_total_parse_bytes: 100,
            ..Options::default()
        };
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &opts, (100, false, 0));
        assert!(r.out.files.is_empty());
        assert_eq!(r.out.incomplete, ["uses_parse_budget"]);
    }

    #[test]
    fn a_blob_at_many_paths_is_charged_to_the_parse_budget_once() {
        let one = repo_of(&[("src/a.rs", CALLER)]);
        let many = repo_of(&[
            ("src/a.rs", CALLER),
            ("src/b.rs", CALLER),
            ("src/c.rs", CALLER),
            ("src/d.rs", CALLER),
        ]);
        let opts = Options::default();
        let (a, b) = (
            scan(&one, &["src/lib.rs"], &["tgt"], &opts, FRESH),
            scan(&many, &["src/lib.rs"], &["tgt"], &opts, FRESH),
        );
        assert!(a.parse_used >= CALLER.len() as u64);
        assert_eq!(a.parse_used, b.parse_used);
        assert_eq!(a.idents_used, b.idents_used);
        assert_eq!((a.out.files.len(), b.out.files.len()), (1, 4));
        // The paths share one parse.
        assert!(Rc::ptr_eq(&b.out.files[0].symbols, &b.out.files[3].symbols));
    }

    #[test]
    fn the_identifier_records_of_a_scanned_file_are_charged_and_cut_at_the_cap() {
        let s = repo_of(&[("src/caller.rs", CALLER)]);
        let opts = Options::default();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &opts, FRESH);
        assert!(r.idents_used >= 2, "{}", r.idents_used);
        assert!(r.out.incomplete.is_empty());
        // One record of room: the index is cut, and the model says so.
        let tight = Options {
            max_index_records: 1,
            ..Options::default()
        };
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &tight, FRESH);
        assert_eq!(r.out.incomplete, ["uses_records"]);
        assert_eq!(r.idents_used, 1);
        // No room at all, because the changed files used it.
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &tight, (0, false, 1));
        assert_eq!(r.out.incomplete, ["uses_records"]);
    }

    #[test]
    fn a_hit_file_that_is_not_utf8_is_unparsed_and_not_charged() {
        let mut repo = RepoBuilder::new();
        repo.write("src/lib.rs", OLD.as_bytes());
        repo.write("src/bad.rs", b"fn user() { tgt(); } // \xff\xfe\n");
        let base = repo.commit("base");
        repo.write("src/lib.rs", NEW.as_bytes());
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &Options::default(), FRESH);
        assert!(r.out.files.is_empty());
        assert_eq!(r.out.incomplete, ["uses_unparsed"]);
        assert_eq!(r.parse_used, 0);
        assert_eq!(counts().2, 0);
    }

    #[test]
    fn the_total_of_directory_entries_stops_the_deepest_and_says_dir_entries() {
        let mut repo = RepoBuilder::new();
        for d in ["a", "a/b", "a/b/c"] {
            repo.write(format!("{d}/lib.rs"), OLD.as_bytes());
            repo.write(format!("{d}/caller.rs"), CALLER.as_bytes());
        }
        let base = repo.commit("base");
        for d in ["a", "a/b", "a/b/c"] {
            repo.write(format!("{d}/lib.rs"), NEW.as_bytes());
        }
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let names = ["tgt"];
        let changed = ["a/lib.rs", "a/b/lib.rs", "a/b/c/lib.rs"];
        // Everything fits.
        let r = scan(&s, &changed, &names, &Options::default(), FRESH);
        assert_eq!(
            paths_of(&r),
            ["a/b/c/caller.rs", "a/b/caller.rs", "a/caller.rs"]
        );
        // The root (1 entry), `a` (3) and `a/b` (3) cost 7: `a/b/c` is not read.
        SCAN_ENTRIES_TOTAL.with(|c| c.set(7));
        let r = scan(&s, &changed, &names, &Options::default(), FRESH);
        SCAN_ENTRIES_TOTAL.with(|c| c.set(MAX_SCAN_ENTRIES_TOTAL));
        assert_eq!(paths_of(&r), ["a/b/caller.rs", "a/caller.rs"]);
        assert_eq!(r.out.incomplete, ["dir_entries"]);
    }

    #[test]
    fn a_blob_named_by_a_changed_path_is_not_a_candidate() {
        // `lib.rs` holds `tgt` and is changed: it is read for its own parse
        // only. A renamed file's new path is a changed path too.
        let s = repo_of(&[("src/caller.rs", CALLER)]);
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &Options::default(), FRESH);
        assert_eq!(paths_of(&r), ["src/caller.rs"]);
        assert_eq!(counts().1, 1);
        // A deleted file has no new path: it names no directory.
        let repo = Repo::open(s.repo.path()).expect("opens");
        let head = repo.resolve_commit(&s.head).expect("head");
        let mut parsers = Parsers::new();
        let (mut used, mut spent, mut idents) = (0u64, false, 0usize);
        let out = scan_unchanged(
            &repo,
            head,
            &[(Some(b"src/gone.rs"), None)],
            &names_of(&["tgt"]),
            &Options::default(),
            &mut Meters {
                parsers: &mut parsers,
                parse_used: &mut used,
                parse_spent: &mut spent,
                idents_used: &mut idents,
            },
        );
        assert!(out.files.is_empty() && out.incomplete.is_empty());
    }
}
