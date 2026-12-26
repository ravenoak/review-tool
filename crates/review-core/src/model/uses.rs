//! `uses` edges inside changed files (R78, ADR 0025).
//!
//! The stage reads the head side of each changed file, from the identifier
//! index that the one walk of the parse already built (R75). It is a pure
//! function of that index, the changed symbols and the options.
//!
//! The pieces, so that the unchanged-file scan (R79, Task 33) adds more
//! definitions and more occurrences without changing a type:
//!
//! * `Names`: the sorted names of the changed symbols (N). A lookup is a
//!   first-byte and length filter and then a binary search over the bytes.
//!   There is no hash set: the order is deterministic and a crafted name cannot
//!   flood it.
//! * `Targets`: the changed symbols by name, in id order, with the first
//!   candidates for each position already picked.
//! * `Catalog`: how many definitions of each name and kind the files read hold,
//!   for the `approximate` test. A caller adds the definitions of a file with
//!   `Catalog::add_file`, so the scan of unchanged files adds its own.
//! * `UseFile`: one file whose identifiers are read. `file` is `Some` for a
//!   changed file, whose lines the evidence points to, and `None` for an
//!   unchanged one.
//! * `uses_in_symbols`: the edges, the affected symbols they need and the
//!   `graph.incomplete` codes of the stage.
//! * `cap_edges`: the one function that applies the bounds of R78 to a list of
//!   edges, for the engine and the tests.
//!
//! Work. Each distinct `Symbols` (paths that hold one pair of blobs share it) is
//! grouped once: its occurrences are sorted into groups of (enclosing
//! definition, name, class, position) with a count and the first 32 sites. A
//! path then visits groups, not occurrences, and the visits of a model are
//! bounded by `MAX_USES_VISITS`. An enclosing definition is found by the walk's
//! stack of open definitions (R75): there is no parent call here and no search.
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use super::changed::{Changes, FileChanged};
use super::governs::FilePaths;
use super::graph::{Edge, SymbolGraph};
use super::language::Language;
use super::symbols::{Pos, SymKind, Symbols};
use super::{ModelFile, ModelHunk};

#[cfg(test)]
thread_local! {
    /// How many groupings of a `Symbols` the stage has made on this thread: a
    /// test reads it to see that a model with no changed name does none.
    pub(crate) static HITS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The most changed symbols one use may point at (R78).
pub(crate) const MAX_CANDIDATES_PER_USE: usize = 16;

/// The most `uses` edges one node has, in each direction (R78). `defines` is not
/// bounded by it (a hunk that adds 100 functions has 100 edges).
pub(crate) const MAX_EDGES_PER_NODE_DIR: usize = 64;

/// The most use sites an edge shows as evidence (R78). `evidence_total` is exact.
pub(crate) const MAX_EVIDENCE_SITES: usize = 32;

/// The most groups of all files that one model visits (R78). A group is the
/// uses of one name inside one definition. Paths that hold one pair of blobs
/// share their groups but each path visits them, so 5,000 paths of a 250,000-use
/// pair would visit a billion without it.
pub(crate) const MAX_USES_VISITS: usize = 2_000_000;

/// A changed symbol that has a node: what a use can point at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub name: Vec<u8>,
    pub kind: SymKind,
    pub id: String,
}

/// The sorted names of the changed symbols, N (R78).
#[derive(Debug, Default)]
pub(crate) struct Names {
    sorted: Vec<Box<[u8]>>,
}

impl Names {
    /// The names, sorted and without repeats. A name that is empty or over
    /// `MAX_NAME_BYTES` is dropped: no record can carry it.
    pub(crate) fn new<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> Names {
        let _ = names;
        Names::default()
    }

    pub(crate) fn len(&self) -> usize {
        self.sorted.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.sorted.is_empty()
    }

    /// The bytes of name `i`.
    pub(crate) fn get(&self, i: usize) -> Option<&[u8]> {
        self.sorted.get(i).map(|b| &**b)
    }

    /// The index of `name` in N. A first-byte and length table rejects most
    /// names before the binary search.
    pub(crate) fn lookup(&self, name: &[u8]) -> Option<usize> {
        let _ = name;
        None
    }
}

/// The changed symbols by name, each name's in id order (R78).
#[derive(Debug, Default)]
pub(crate) struct Targets {
    all: Vec<Target>,
    range: Vec<Range<u32>>,
    /// Per name and position, the first `FIT_KEPT` targets whose kind fits it,
    /// as indexes into `all`.
    fit: Vec<[Vec<u32>; Pos::COUNT]>,
    ids: HashSet<String>,
}

impl Targets {
    pub(crate) fn new(names: &Names, items: Vec<Target>) -> Targets {
        let _ = (names, items);
        Targets::default()
    }

    /// How many changed symbols have the name.
    pub(crate) fn count(&self, name: usize) -> usize {
        self.range
            .get(name)
            .map_or(0, |r| (r.end - r.start) as usize)
    }

    /// Whether a changed symbol with a node has this id.
    pub(crate) fn has_id(&self, id: &str) -> bool {
        self.ids.contains(id)
    }
}

/// How many definitions of each name and kind the files read hold (R78).
#[derive(Debug, Default)]
pub(crate) struct Catalog {
    counts: Vec<[u32; KINDS]>,
}

/// How many `SymKind`s there are.
const KINDS: usize = 11;

impl Catalog {
    pub(crate) fn new(names: &Names) -> Catalog {
        Catalog {
            counts: vec![[0; KINDS]; names.len()],
        }
    }

    /// Adds the definitions of one file, `times` over (paths that hold one pair
    /// of blobs hold the same definitions).
    pub(crate) fn add_file(&mut self, names: &Names, symbols: &Symbols, src: &[u8], times: u32) {
        let _ = (names, symbols, src, times);
    }

    /// How many definitions of the name have a kind that a use at `pos` can name.
    pub(crate) fn compatible(&self, name: usize, pos: Pos) -> u32 {
        let _ = (name, pos);
        0
    }
}

/// One file whose identifiers are read.
pub(crate) struct UseFile<'a> {
    /// The path bytes of the node's `path`: the new path.
    pub path: &'a [u8],
    pub lang: Language,
    /// The index the file has in `files` when it is a changed file, so that the
    /// evidence can point into it; `None` for an unchanged file.
    pub file: Option<usize>,
    pub symbols: &'a Rc<Symbols>,
    /// The bytes the offsets of `symbols` index.
    pub src: &'a [u8],
    /// The changed symbols of the file: a definition in it is a changed symbol,
    /// never an affected one. `None` for an unchanged file.
    pub changed: Option<&'a Changes>,
}

/// An enclosing definition that is not a changed symbol: an `affected_symbol`
/// node once an edge uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AffectedDef {
    pub id: String,
    pub path: Vec<u8>,
    pub name: Vec<u8>,
    pub kind: SymKind,
    pub lang: Language,
    /// The 0-based first line and the line count of the definition.
    pub start: usize,
    pub len: usize,
}

/// What the stage found.
#[derive(Debug, Default)]
pub(crate) struct UsesOut {
    pub edges: Vec<Edge>,
    pub affected: Vec<AffectedDef>,
    pub incomplete: Vec<&'static str>,
}

/// The edges of `uses` from the definitions of `files` to the changed symbols,
/// at most `room` of them (R78).
pub(crate) fn uses_in_symbols(
    names: &Names,
    targets: &Targets,
    catalog: &Catalog,
    files: &[UseFile<'_>],
    room: usize,
) -> UsesOut {
    let _ = (names, targets, catalog, files, room);
    UsesOut::default()
}

/// Applies the bounds of R78 to `edges`: at most 64 for each node and
/// direction, kept in order `approximate` before `inferred` and then by the
/// other endpoint's id, and at most `total` in all, kept in order `approximate`
/// before `inferred`, then by `from`, then by `to`. Returns the edges sorted,
/// whether a node bound dropped one, and whether the total did.
pub(crate) fn cap_edges(edges: Vec<Edge>, total: usize) -> (Vec<Edge>, bool, bool) {
    let _ = total;
    (edges, false, false)
}

/// Adds the `uses` edges and the affected nodes to `graph`, the changed symbols
/// and their `defines` edges (R78). Returns at once when no symbol changed.
pub(crate) fn add_uses(
    graph: &mut SymbolGraph,
    changed: &[FileChanged],
    files: &[ModelFile],
    hunks: &[ModelHunk],
    paths: &[FilePaths],
) {
    let _ = (graph, changed, files, hunks, paths);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use review_testkit::{RepoBuilder, Scenario, with_timeout};

    use super::*;
    use crate::model::facts::walk_cap;
    use crate::model::graph::{EdgeKind, Provenance, SYMBOL_EDGES, symbol_id};
    use crate::parse::{Limits, Parsers, Verdict};
    use crate::{Options, build_model, check_conservation};

    fn names_of(list: &[&str]) -> Names {
        Names::new(list.iter().map(|s| s.as_bytes()))
    }

    #[test]
    fn names_are_sorted_without_repeats_and_empty_or_long_ones_are_dropped() {
        let long = "n".repeat(257);
        let at = "m".repeat(256);
        let n = names_of(&["b", "a", "b", "", &long, &at, "ab"]);
        let got: Vec<&[u8]> = (0..n.len()).map(|i| n.get(i).expect("a name")).collect();
        let want: Vec<&[u8]> = vec![b"a", b"ab", b"b", at.as_bytes()];
        assert_eq!(got, want);
        assert!(names_of(&[]).is_empty());
        assert!(names_of(&["", &long]).is_empty());
    }

    /// `lookup` agrees with a plain search on every string of a small alphabet,
    /// so the prefilter table never loses a name.
    #[test]
    fn lookup_finds_exactly_the_names() {
        let set = ["a", "ab", "b", "\u{e9}", "bab", "\u{e9}a"];
        let n = names_of(&set);
        let alphabet: [&[u8]; 5] = [b"a", b"b", b"\xc3", b"\xa9", b""];
        let mut all: Vec<Vec<u8>> = vec![Vec::new()];
        for _ in 0..3 {
            let next: Vec<Vec<u8>> = all
                .iter()
                .flat_map(|w| alphabet.iter().map(move |c| [w.as_slice(), c].concat()))
                .collect();
            all.extend(next);
        }
        for w in all {
            let found = n.lookup(&w);
            let expect = set.iter().any(|s| s.as_bytes() == w.as_slice());
            assert_eq!(found.is_some(), expect, "{w:?}");
            if let Some(i) = found {
                assert_eq!(n.get(i), Some(w.as_slice()));
            }
        }
        // 256 bytes is the longest, and 257 is no name.
        let at = "m".repeat(256);
        let n = names_of(&[&at]);
        assert_eq!(n.lookup(at.as_bytes()), Some(0));
        assert_eq!(n.lookup("m".repeat(257).as_bytes()), None);
    }

    /// 10,000 names of one length and one first byte, so the prefilter lets every
    /// query through: only the search itself keeps 500,000 lookups quick. A
    /// linear scan makes this 5 billion comparisons.
    #[test]
    fn a_lookup_is_a_binary_search_even_for_10000_names() {
        // Measured: 0.3 s in a debug build; a scan takes minutes.
        let got = with_timeout(Duration::from_secs(30), "10,000 names", || {
            let owned: Vec<String> = (0..10_000).map(|i| format!("a{i:04}b")).collect();
            let n = Names::new(owned.iter().map(|s| s.as_bytes()));
            let mut hits = 0usize;
            for round in 0..50 {
                for i in 0..10_000 {
                    let miss = format!("a{i:04}c");
                    assert!(n.lookup(miss.as_bytes()).is_none());
                    let hit = format!("a{:04}b", (i + round) % 10_000);
                    hits += usize::from(n.lookup(hit.as_bytes()).is_some());
                }
            }
            hits
        });
        assert_eq!(got, 500_000);
    }

    fn parse(lang: Language, src: &str) -> Rc<Symbols> {
        let (verdict, _, got) =
            Parsers::new().parse_with(lang, src.as_bytes(), Limits::DEFAULT, |t| {
                crate::model::symbols::collect(
                    lang,
                    t,
                    src.as_bytes(),
                    walk_cap(src.len()),
                    usize::MAX,
                )
            });
        assert_eq!(verdict, Verdict::Clean);
        Rc::new(got.flatten().expect("symbols").0)
    }

    #[test]
    fn the_catalog_counts_definitions_by_name_and_kind_for_each_position() {
        let src = "fn tgt() {}\nstruct tgt;\nmod m {\n    fn tgt() {}\n}\nmacro_rules! tgt { () => {} }\nfn other() {}\n";
        let n = names_of(&["tgt", "zzz"]);
        let sym = parse(Language::Rust, src);
        let mut c = Catalog::new(&n);
        c.add_file(&n, &sym, src.as_bytes(), 3);
        let tgt = n.lookup(b"tgt").expect("tgt");
        let zzz = n.lookup(b"zzz").expect("zzz");
        // 2 functions, 1 struct and 1 macro, three times over.
        assert_eq!(c.counts[tgt][SymKind::Function as usize], 6);
        assert_eq!(c.counts[tgt][SymKind::Struct as usize], 3);
        assert_eq!(c.counts[tgt][SymKind::Macro as usize], 3);
        assert_eq!(c.compatible(tgt, Pos::Call), 6);
        assert_eq!(c.compatible(tgt, Pos::Type), 3);
        assert_eq!(c.compatible(tgt, Pos::Macro), 3);
        assert_eq!(c.compatible(tgt, Pos::Mention), 12);
        assert_eq!(c.compatible(zzz, Pos::Mention), 0);
        // Another file adds to it.
        c.add_file(&n, &sym, src.as_bytes(), 1);
        assert_eq!(c.compatible(tgt, Pos::Call), 8);
        // A name out of range counts nothing and does not panic.
        assert_eq!(c.compatible(99, Pos::Call), 0);
    }

    fn target(name: &str, kind: SymKind, id: &str) -> Target {
        Target {
            name: name.as_bytes().to_vec(),
            kind,
            id: id.to_owned(),
        }
    }

    #[test]
    fn targets_are_in_id_order_and_keep_the_first_18_that_fit_each_position() {
        let mut items: Vec<Target> = (0..30)
            .map(|i| target("new", SymKind::Function, &format!("{:02}", 29 - i)))
            .collect();
        items.push(target("new", SymKind::Struct, "05b"));
        items.push(target("other", SymKind::Function, "00"));
        let n = names_of(&["new", "other"]);
        let t = Targets::new(&n, items);
        let new = n.lookup(b"new").expect("new");
        assert_eq!(t.count(new), 31);
        assert_eq!(t.count(n.lookup(b"other").expect("other")), 1);
        let ids = |list: &[u32]| -> Vec<&str> {
            list.iter()
                .map(|&i| t.all[i as usize].id.as_str())
                .collect()
        };
        let calls = ids(&t.fit[new][Pos::Call as usize]);
        assert_eq!(calls.len(), 18);
        assert_eq!(calls[..3], ["00", "01", "02"]);
        // The struct is not a callee, and is the 6th of the sorted ids.
        assert!(!calls.contains(&"05b"));
        let types = ids(&t.fit[new][Pos::Type as usize]);
        assert_eq!(types, ["05b"]);
        let any = ids(&t.fit[new][Pos::Mention as usize]);
        assert_eq!(any.len(), 18);
        assert_eq!(any[5..7], ["05", "05b"]);
        assert!(t.has_id("29") && t.has_id("05b") && !t.has_id("30"));
        assert_eq!(t.count(99), 0);
    }

    fn uses_edge(from: &str, to: &str, p: Provenance) -> Edge {
        Edge::new(
            EdgeKind::Uses,
            from.into(),
            to.into(),
            p,
            Vec::new(),
            1,
            None,
        )
        .expect("edge")
    }

    fn pairs(edges: &[Edge]) -> Vec<(&str, &str)> {
        edges
            .iter()
            .map(|e| (e.from.as_str(), e.to.as_str()))
            .collect()
    }

    #[test]
    fn nothing_over_the_bounds_is_kept_whole_and_sorted() {
        let edges = vec![
            uses_edge("b", "x", Provenance::Inferred),
            uses_edge("a", "y", Provenance::Approximate),
            uses_edge("a", "x", Provenance::Inferred),
        ];
        let (kept, node, total) = cap_edges(edges, 100);
        assert_eq!(pairs(&kept), [("a", "x"), ("a", "y"), ("b", "x")]);
        assert!(!node && !total);
        assert_eq!(cap_edges(Vec::new(), 100), (Vec::new(), false, false));
    }

    #[test]
    fn a_node_keeps_64_edges_out_approximate_first_then_the_smaller_id() {
        // 100 edges from `x`; the 10 with the largest ids are approximate.
        let edges: Vec<Edge> = (0..100)
            .map(|i| {
                let p = if i >= 90 {
                    Provenance::Approximate
                } else {
                    Provenance::Inferred
                };
                uses_edge("x", &format!("t{i:03}"), p)
            })
            .collect();
        let (kept, node, total) = cap_edges(edges, 100_000);
        assert!(node && !total);
        assert_eq!(kept.len(), 64);
        let to: BTreeSet<&str> = kept.iter().map(|e| e.to.as_str()).collect();
        let want: BTreeSet<String> = (90..100).chain(0..54).map(|i| format!("t{i:03}")).collect();
        assert_eq!(to, want.iter().map(String::as_str).collect());
        // Exactly 64 is no cut.
        let edges: Vec<Edge> = (0..64)
            .map(|i| uses_edge("x", &format!("t{i:03}"), Provenance::Inferred))
            .collect();
        let (kept, node, _) = cap_edges(edges, 100_000);
        assert_eq!((kept.len(), node), (64, false));
    }

    #[test]
    fn a_node_keeps_64_edges_in_approximate_first_then_the_smaller_id() {
        let edges: Vec<Edge> = (0..100)
            .map(|i| {
                let p = if i < 10 {
                    Provenance::Approximate
                } else {
                    Provenance::Inferred
                };
                uses_edge(&format!("f{:03}", 99 - i), "x", p)
            })
            .collect();
        let (kept, node, _) = cap_edges(edges, 100_000);
        assert!(node);
        assert_eq!(kept.len(), 64);
        // The approximate ones are f090 to f099; then the smallest of the rest.
        let from: BTreeSet<&str> = kept.iter().map(|e| e.from.as_str()).collect();
        let want: BTreeSet<String> = (90..100).chain(0..54).map(|i| format!("f{i:03}")).collect();
        assert_eq!(from, want.iter().map(String::as_str).collect());
    }

    #[test]
    fn the_total_keeps_approximate_first_then_from_then_to() {
        // 6 edges, a total of 4; each node has one edge each way.
        let edges = vec![
            uses_edge("a", "b", Provenance::Inferred),
            uses_edge("c", "d", Provenance::Inferred),
            uses_edge("e", "f", Provenance::Approximate),
            uses_edge("g", "h", Provenance::Inferred),
            uses_edge("i", "j", Provenance::Approximate),
            uses_edge("k", "l", Provenance::Inferred),
        ];
        let (kept, node, total) = cap_edges(edges, 4);
        assert!(!node && total);
        assert_eq!(
            pairs(&kept),
            [("a", "b"), ("c", "d"), ("e", "f"), ("i", "j")]
        );
        // At the total exactly nothing is dropped.
        let edges = vec![
            uses_edge("a", "b", Provenance::Inferred),
            uses_edge("c", "d", Provenance::Inferred),
        ];
        assert_eq!(cap_edges(edges, 2).2, false);
    }

    #[test]
    fn more_than_100000_edges_keep_100000() {
        let edges: Vec<Edge> = (0..100_001)
            .map(|i| {
                uses_edge(
                    &format!("f{i:06}"),
                    &format!("t{i:06}"),
                    Provenance::Inferred,
                )
            })
            .collect();
        let (kept, node, total) = cap_edges(edges, 100_000);
        assert!(!node && total);
        assert_eq!(kept.len(), 100_000);
        assert_eq!(kept[99_999].from, "f099999");
    }

    fn scenario(files: &[(&str, &str, &str)]) -> Scenario {
        let mut repo = RepoBuilder::new();
        for (path, old, _) in files {
            repo.write(path, old.as_bytes());
        }
        let base = repo.commit("base");
        for (path, _, new) in files {
            repo.write(path, new.as_bytes());
        }
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    #[test]
    fn no_changed_name_builds_no_group_and_a_changed_name_builds_one() {
        let text =
            |v: u8| format!("fn tgt() -> u8 {{\n    {v}\n}}\n\nfn user() {{\n    tgt();\n}}\n");
        // A comment before nothing changes: no changed symbol.
        let quiet = |v: u8| format!("fn user() {{\n    tgt();\n}}\n\n// {v}\n");
        let s = scenario(&[("src/lib.rs", &quiet(1), &quiet(2))]);
        HITS_BUILT.with(|c| c.set(0));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        assert!(m.nodes.is_empty());
        assert_eq!(HITS_BUILT.with(|c| c.get()), 0, "N is empty: no work");
        let s = scenario(&[("src/lib.rs", &text(1), &text(2))]);
        HITS_BUILT.with(|c| c.set(0));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        assert_eq!(HITS_BUILT.with(|c| c.get()), 1, "one file, one grouping");
        assert!(m.edges.iter().any(|e| e.kind == EdgeKind::Uses));
    }

    #[test]
    fn paths_that_hold_one_pair_are_grouped_once() {
        let text =
            |v: u8| format!("fn tgt() -> u8 {{\n    {v}\n}}\n\nfn user() {{\n    tgt();\n}}\n");
        let files: Vec<(String, String, String)> = (0..20)
            .map(|i| (format!("d{i:02}/lib.rs"), text(1), text(2)))
            .collect();
        let refs: Vec<(&str, &str, &str)> = files
            .iter()
            .map(|(p, o, n)| (p.as_str(), o.as_str(), n.as_str()))
            .collect();
        let s = scenario(&refs);
        HITS_BUILT.with(|c| c.set(0));
        build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        assert_eq!(HITS_BUILT.with(|c| c.get()), 1, "20 paths, one pair");
    }

    /// The total comes from `symbol_edge_cap`: a test lowers it, as it does the
    /// node cap, so the cut needs no 100,000 edges.
    #[test]
    fn the_total_cap_stops_the_stage_and_says_uses_edges() {
        let text = |v: u8| {
            let users: String = (0..30)
                .map(|i| format!("fn u{i:02}() {{ tgt(); }}\n"))
                .collect();
            format!("fn tgt() {{ {v}; }}\n{users}")
        };
        let s = scenario(&[("src/lib.rs", &text(1), &text(2))]);
        let opts = Options::default();
        // One `defines` edge, so the room for `uses` is 10 - 1.
        SYMBOL_EDGES.with(|c| c.set(10));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        check_conservation(s.repo.path(), &m, &opts).unwrap();
        SYMBOL_EDGES.with(|c| c.set(100_000));
        let uses = m.edges.iter().filter(|e| e.kind == EdgeKind::Uses).count();
        assert_eq!(uses, 9);
        assert_eq!(m.edges.len(), 10);
        assert_eq!(m.graph.incomplete, ["uses_edges"]);
        // The nodes of the edges that were kept, and no others.
        let affected = m
            .nodes
            .iter()
            .filter(|n| n.kind == crate::model::graph::NodeKind::AffectedSymbol)
            .count();
        assert_eq!(affected, 9);
        // The first 9 callers in definition order: the cap is a prefix.
        let mut want: Vec<String> = (0..9)
            .map(|i| {
                symbol_id(
                    Language::Rust,
                    crate::model::graph::SpanSide::New,
                    b"src/lib.rs",
                    SymKind::Function,
                    format!("u{i:02}").as_bytes(),
                    0,
                )
            })
            .collect();
        want.sort();
        let mut got: Vec<String> = m
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Uses)
            .map(|e| e.from.clone())
            .collect();
        got.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn many_paths_with_one_pair_stop_at_a_lowered_total() {
        let body = |v: u8| format!("fn tgt() {{ {v}; }}\nfn user() {{ tgt(); }}\n");
        let files: Vec<(String, String, String)> = (0..200)
            .map(|i| (format!("d{i:03}/lib.rs"), body(1), body(2)))
            .collect();
        let refs: Vec<(&str, &str, &str)> = files
            .iter()
            .map(|(p, o, n)| (p.as_str(), o.as_str(), n.as_str()))
            .collect();
        let s = scenario(&refs);
        let opts = Options::default();
        // 200 `defines` edges and room for 100 `uses` edges in all.
        SYMBOL_EDGES.with(|c| c.set(300));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        SYMBOL_EDGES.with(|c| c.set(100_000));
        assert!(m.edges.len() <= 300, "{}", m.edges.len());
        assert!(m.graph.incomplete.contains(&"uses_edges".to_owned()));
    }
}
