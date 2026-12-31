//! Forged models for the graph checks (M1.5a Task 27, R74, ADR 0017).
//!
//! Each model is an honest one, built by the engine, with one field tampered.
//! `independent_checks` stops before the recompute, so a failure here is the
//! named check and not the rebuild that would refuse any model that differs
//! from the engine's. `check_conservation` is run on the same model too and
//! must give the same code.

use super::*;
use crate::escape_text;
use crate::model::clause_stage::{MAX_CLAUSE_BYTES, MAX_CLAUSE_EDGES, MAX_CLAUSE_NODES};
use crate::model::graph::{
    DocState, Edge, EdgeKind, Node, NodeKind, Provenance, Scope, Span, SpanSide, TestKind, doc_id,
    finish, provenance_allowed, test_id,
};
use review_testkit::{RepoBuilder, Scenario, TreeEnt, tree_scenario};

struct Fx {
    s: Scenario,
    m: Model,
}

fn fx(s: Scenario) -> Fx {
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"));
    Fx { s, m }
}

fn message(r: Result<(), Error>) -> String {
    match r {
        Err(Error::Conservation(m)) => m,
        other => panic!("expected a conservation failure, got {other:?}"),
    }
}

impl Fx {
    fn independent(&self, m: &Model, opts: &Options) -> Result<(), Error> {
        independent_checks(&Repo::open(self.s.repo.path()).unwrap(), m, opts)
    }

    /// The model passes the independent checks and the whole check.
    fn passes(&self, m: &Model) {
        self.independent(m, &Options::default())
            .unwrap_or_else(|e| panic!("independent_checks: {e}"));
        check_conservation(self.s.repo.path(), m, &Options::default())
            .unwrap_or_else(|e| panic!("check_conservation: {e}"));
    }

    /// The model fails with `code`, from the independent checks alone and from
    /// the whole check. Returns the message.
    fn fails(&self, m: &Model, code: &str) -> String {
        self.fails_with(m, &Options::default(), code)
    }

    fn fails_with(&self, m: &Model, opts: &Options, code: &str) -> String {
        let got = message(self.independent(m, opts));
        assert!(
            got.starts_with(&format!("{code} (")),
            "expected {code}, got {got}"
        );
        let whole = message(check_conservation(self.s.repo.path(), m, opts));
        assert_eq!(whole, got, "the whole check says the same");
        got
    }

    /// The model passes the independent checks and fails the recompute with
    /// the part named.
    fn recompute_fails(&self, m: &Model, part: &str) {
        self.independent(m, &Options::default())
            .unwrap_or_else(|e| panic!("independent_checks: {e}"));
        let got = message(check_conservation(
            self.s.repo.path(),
            m,
            &Options::default(),
        ));
        assert_eq!(got, format!("recompute ({part})"));
    }
}

// ---- scenarios ----

fn rs_fn(name: &str, delta: u32) -> String {
    format!(
        "fn {name}(count: u32) -> u32 {{\n    let shifted = count + {delta};\n    shifted\n}}\n"
    )
}

/// A root `AGENTS.md`, and `big.rs` split in two. Edges: one `moved_from`
/// (three items, `big.rs` to `part.rs`) and two `governs` from the one node.
/// Edge order: `moved_from` first, then the two `governs`.
fn rich() -> Fx {
    let (keep, f1, f2, f3) = (
        rs_fn("split_keep", 1),
        rs_fn("split_one", 2),
        rs_fn("split_two", 3),
        rs_fn("split_three", 4),
    );
    let mut repo = RepoBuilder::new();
    repo.write("AGENTS.md", b"rules\n");
    repo.write(
        "big.rs",
        [&keep, &f1, &f2, &f3]
            .map(String::as_str)
            .join("\n")
            .as_bytes(),
    );
    let base = repo.commit("base");
    repo.write("big.rs", keep.as_bytes());
    repo.write(
        "part.rs",
        [&f1, &f2, &f3].map(String::as_str).join("\n").as_bytes(),
    );
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

/// Three docs with a state each: `AGENTS.md` modified, `CLAUDE.md` deleted and
/// `a/AGENTS.md` unchanged. `a/x.txt` is edited and `a/added.txt` is added.
fn docs() -> Fx {
    let rules = TreeEnt::File(b"rules\n");
    fx(tree_scenario(
        &[
            (b"AGENTS.md", rules),
            (b"CLAUDE.md", rules),
            (b"a/AGENTS.md", rules),
            (b"a/x.txt", TreeEnt::File(b"one\n")),
        ],
        &[
            (b"AGENTS.md", Some(TreeEnt::File(b"rules, edited\n"))),
            (b"CLAUDE.md", None),
            (b"a/x.txt", Some(TreeEnt::File(b"one\ntwo\n"))),
            (b"a/added.txt", Some(TreeEnt::File(b"new\n"))),
        ],
    ))
}

/// Eleven `same_edit_as` edges, then one `deviates_from`.
fn group() -> Fx {
    fx(review_testkit::mechanical_group_with_deviant())
}

// ---- helpers on a model ----

fn kind_at(m: &Model, kind: EdgeKind) -> usize {
    m.edges
        .iter()
        .position(|e| e.kind == kind)
        .unwrap_or_else(|| panic!("no {kind:?} edge"))
}

fn node_at(m: &Model, path: &str) -> usize {
    m.nodes
        .iter()
        .position(|n| n.path == path)
        .unwrap_or_else(|| panic!("no node {path}"))
}

fn hunk_of<'a>(m: &'a Model, path: &str) -> &'a ModelHunk {
    let file = m
        .files
        .iter()
        .position(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
        .unwrap_or_else(|| panic!("no file {path}"));
    m.hunks.iter().find(|h| h.file == file).expect("a hunk")
}

fn new_span(h: &ModelHunk) -> Span {
    Span {
        file: h.file,
        side: SpanSide::New,
        start: h.new_start,
        len: h.new_len,
    }
}

/// The `governs` edge whose hunk is in a file of this status.
fn governs_to_status(m: &Model, status: &str) -> usize {
    m.edges
        .iter()
        .position(|e| {
            e.kind == EdgeKind::Governs
                && m.hunks
                    .iter()
                    .find(|h| h.id == e.to)
                    .is_some_and(|h| m.files[h.file].status == status)
        })
        .unwrap_or_else(|| panic!("no governs edge to a {status} file"))
}

// ---- the honest models ----

#[test]
fn the_honest_graph_models_pass() {
    let (rich, docs, group) = (rich(), docs(), group());
    // `rich` and `group` are Rust files, so they also have `defines` edges and
    // symbol nodes (M1.5b): the counts below are of the M1.5a kinds.
    let of = |m: &Model, k: EdgeKind| m.edges.iter().filter(|e| e.kind == k).count();
    let docs_in = |m: &Model| m.nodes.iter().filter(|n| n.kind == NodeKind::Doc).count();
    // The `in_clause` edges of M3.1 belong to the clause nodes of a changed
    // governance Markdown file, and are counted in their own tests.
    assert_eq!(
        rich.m.edges.len() - of(&rich.m, EdgeKind::Defines) - of(&rich.m, EdgeKind::InClause),
        3,
        "{:?}",
        rich.m.edges
    );
    assert_eq!(rich.m.edges[0].kind, EdgeKind::MovedFrom);
    assert_eq!(rich.m.edges[0].evidence.len(), 6);
    assert_eq!(docs_in(&rich.m), 1);
    assert_eq!(docs_in(&docs.m), 3);
    assert_eq!(
        group.m.edges.len() - of(&group.m, EdgeKind::Defines) - of(&group.m, EdgeKind::InClause),
        12
    );
    let state = |m: &Model, p: &str| m.nodes[node_at(m, p)].state;
    assert_eq!(state(&docs.m, "AGENTS.md"), DocState::Modified);
    assert_eq!(state(&docs.m, "CLAUDE.md"), DocState::Deleted);
    assert_eq!(state(&docs.m, "a/AGENTS.md"), DocState::Unchanged);
    for f in [&rich, &docs, &group] {
        f.passes(&f.m);
    }
}

// ---- graph_order ----

#[test]
fn swapped_edges_are_graph_order() {
    let f = group();
    let mut m = f.m.clone();
    m.edges.swap(0, 1);
    f.fails(&m, "graph_order");
}

#[test]
fn edges_of_two_kinds_in_the_wrong_rank_are_graph_order() {
    let f = rich();
    let mut m = f.m.clone();
    // `governs` (rank 3) before `moved_from` (rank 0).
    m.edges.rotate_left(1);
    f.fails(&m, "graph_order");
}

#[test]
fn a_duplicate_edge_is_graph_order() {
    let f = group();
    let mut m = f.m.clone();
    let dup = m.edges[3].clone();
    m.edges.insert(3, dup);
    f.fails(&m, "graph_order");
}

#[test]
fn a_duplicate_node_id_is_graph_order() {
    let f = rich();
    let mut m = f.m.clone();
    let dup = m.nodes[0].clone();
    m.nodes.push(dup);
    f.fails(&m, "graph_order");
}

#[test]
fn unsorted_nodes_are_graph_order() {
    let f = docs();
    let mut m = f.m.clone();
    m.nodes.swap(0, 2);
    f.fails(&m, "graph_order");
}

#[test]
fn incomplete_must_be_sorted_without_repeats_and_known() {
    let f = rich();
    let known = ["bad_object", "dir_entries", "docs_per_hunk", "move_items"];
    // Any sorted, repeat-free subset of the known set is shaped right (the
    // recompute says whether it is true).
    let mut m = f.m.clone();
    m.graph.incomplete = known.map(str::to_owned).to_vec();
    f.recompute_fails(&m, "graph");
    for (name, list) in [
        ("unsorted", vec!["move_items", "bad_object"]),
        ("repeat", vec!["bad_object", "bad_object"]),
        ("unknown", vec!["nothing"]),
        ("empty text", vec![""]),
        ("case", vec!["Bad_Object"]),
    ] {
        let mut m = f.m.clone();
        m.graph.incomplete = list.into_iter().map(str::to_owned).collect();
        let got = f.fails(&m, "graph_order");
        assert!(got.contains("incomplete"), "{name}: {got}");
    }
    // Five entries cannot be sorted, repeat-free and known: refused by count.
    let mut m = f.m.clone();
    m.graph.incomplete = vec!["bad_object".to_owned(); 100_000];
    f.fails(&m, "graph_order");
}

// ---- graph_self_edge ----

#[test]
fn an_edge_from_a_hunk_to_itself_is_graph_self_edge() {
    let f = group();
    let mut m = f.m.clone();
    m.edges[0].to = m.edges[0].from.clone();
    f.fails(&m, "graph_self_edge");
}

// ---- graph_provenance ----

#[test]
fn provenance_follows_the_one_table_for_every_kind() {
    let (rich, group) = (rich(), group());
    // The table of R69, written out by hand.
    let expected = |kind: EdgeKind, p: Provenance| {
        matches!(
            (kind, p),
            (
                EdgeKind::DeviatesFrom,
                Provenance::Deterministic | Provenance::Approximate
            ) | (_, Provenance::Deterministic)
        )
    };
    for kind in [
        EdgeKind::MovedFrom,
        EdgeKind::SameEditAs,
        EdgeKind::DeviatesFrom,
        EdgeKind::Governs,
    ] {
        let f = if matches!(kind, EdgeKind::SameEditAs | EdgeKind::DeviatesFrom) {
            &group
        } else {
            &rich
        };
        for p in [
            Provenance::Deterministic,
            Provenance::Approximate,
            Provenance::Inferred,
        ] {
            assert_eq!(provenance_allowed(kind, p), expected(kind, p));
            let mut m = f.m.clone();
            let at = kind_at(&m, kind);
            m.edges[at].provenance = p;
            if expected(kind, p) {
                f.independent(&m, &Options::default())
                    .unwrap_or_else(|e| panic!("{kind:?} {p:?}: {e}"));
            } else {
                f.fails(&m, "graph_provenance");
            }
        }
    }
}

// ---- graph_endpoint ----

#[test]
fn an_edge_to_a_node_that_does_not_exist_is_graph_endpoint() {
    let f = group();
    for (name, from, to) in [("to", false, true), ("from", true, false)] {
        let mut m = f.m.clone();
        if to {
            m.edges[0].to = "00".to_owned();
        }
        if from {
            m.edges[0].from = "00".to_owned();
        }
        // The order is not the point of this model: keep it sorted.
        m.edges.sort();
        let got = f.fails(&m, "graph_endpoint");
        assert!(got.starts_with("graph_endpoint ("), "{name}: {got}");
    }
}

#[test]
fn the_endpoint_kinds_must_fit_the_edge_kind() {
    let f = rich();
    let hunk = f.m.hunks[0].id.clone();
    let node = f.m.nodes[0].id.clone();
    let moved = kind_at(&f.m, EdgeKind::MovedFrom);
    let governs = kind_at(&f.m, EdgeKind::Governs);
    let sorted = |mut m: Model| {
        m.edges.sort();
        m
    };
    // `moved_from` to a doc node, and from one.
    let mut m = f.m.clone();
    m.edges[moved].to = node.clone();
    f.fails(&sorted(m), "graph_endpoint");
    let mut m = f.m.clone();
    m.edges[moved].from = node.clone();
    f.fails(&sorted(m), "graph_endpoint");
    // `governs` from a hunk, and to a doc node.
    let mut m = f.m.clone();
    m.edges[governs].from = hunk.clone();
    f.fails(&sorted(m), "graph_endpoint");
    // (`to` a doc node other than the edge's own, so it is no self edge.)
    let d = docs();
    let mut m = d.m.clone();
    let at = kind_at(&m, EdgeKind::Governs);
    m.edges[at].to = m
        .nodes
        .iter()
        .find(|n| n.id != m.edges[at].from)
        .unwrap()
        .id
        .clone();
    d.fails(&sorted(m), "graph_endpoint");
    // The group kinds too.
    let g = group();
    let node_like = f.m.nodes[0].id.clone();
    for kind in [EdgeKind::SameEditAs, EdgeKind::DeviatesFrom] {
        let mut m = g.m.clone();
        let at = kind_at(&m, kind);
        m.edges[at].from = node_like.clone();
        m.edges.sort();
        g.fails(&m, "graph_endpoint");
    }
}

#[test]
fn a_governs_edge_with_no_node_for_its_doc_is_graph_endpoint() {
    let f = rich();
    let mut m = f.m.clone();
    m.nodes.clear();
    f.fails(&m, "graph_endpoint");
}

#[test]
fn scope_belongs_to_governs_alone() {
    let f = rich();
    let mut m = f.m.clone();
    let governs = kind_at(&m, EdgeKind::Governs);
    m.edges[governs].scope = None;
    f.fails(&m, "graph_endpoint");
    let mut m = f.m.clone();
    let moved = kind_at(&m, EdgeKind::MovedFrom);
    m.edges[moved].scope = Some(Scope::Glob);
    f.fails(&m, "graph_endpoint");
}

// ---- graph_span ----

#[test]
fn a_span_with_a_file_outside_the_files_is_graph_span() {
    let f = docs();
    let mut m = f.m.clone();
    let at = kind_at(&m, EdgeKind::Governs);
    m.edges[at].evidence[0].file = m.files.len();
    f.fails(&m, "graph_span");
    m.edges[at].evidence[0].file = usize::MAX;
    f.fails(&m, "graph_span");
}

#[test]
fn a_span_on_a_side_the_file_lacks_is_graph_span() {
    let f = docs();
    // The span is empty and sits at the empty range of the hunk, so only the
    // side check can refuse it.
    let (deleted, added) = (
        governs_to_status(&f.m, "deleted"),
        governs_to_status(&f.m, "added"),
    );
    let hunk_of_edge = |m: &Model, e: usize| {
        m.hunks
            .iter()
            .find(|h| h.id == m.edges[e].to)
            .cloned()
            .unwrap()
    };
    let mut m = f.m.clone();
    let h = hunk_of_edge(&m, deleted);
    assert_eq!((h.new_start, h.new_len), (0, 0));
    m.edges[deleted].evidence[0] = Span {
        file: h.file,
        side: SpanSide::New,
        start: 0,
        len: 0,
    };
    f.fails(&m, "graph_span");
    let mut m = f.m.clone();
    let h = hunk_of_edge(&m, added);
    assert_eq!((h.old_start, h.old_len), (0, 0));
    m.edges[added].evidence[0] = Span {
        file: h.file,
        side: SpanSide::Old,
        start: 0,
        len: 0,
    };
    f.fails(&m, "graph_span");
}

#[test]
fn a_span_outside_its_hunk_is_graph_span() {
    let f = docs();
    // `a/x.txt` gains its second line.
    let h = hunk_of(&f.m, "a/x.txt").clone();
    let at =
        f.m.edges
            .iter()
            .position(|e| e.to == h.id)
            .expect("an edge");
    assert!(h.new_start > 0, "the edit is on the second line");
    let span = |start: usize, len: usize| Span {
        file: h.file,
        side: SpanSide::New,
        start,
        len,
    };
    // The first line is in the file and out of the hunk; so is a longer span,
    // and so is a span that wraps around.
    for bad in [
        span(0, 1),
        span(h.new_start, h.new_len + 1),
        span(h.new_start + 1, h.new_len),
        span(usize::MAX, 2),
        span(h.new_start, usize::MAX),
    ] {
        let mut m = f.m.clone();
        m.edges[at].evidence[0] = bad;
        f.fails(&m, "graph_span");
    }
    // The hunk's own span, and any part of it, is fine.
    let mut m = f.m.clone();
    m.edges[at].evidence[0] = span(h.new_start, h.new_len);
    f.independent(&m, &Options::default()).expect("own span");
}

#[test]
fn a_group_span_must_lie_in_one_of_the_two_hunks() {
    let f = group();
    let mut m = f.m.clone();
    let other = hunk_of(&m, "calls/other.rs");
    // `calls/other.rs` is in neither hunk of the edge.
    m.edges[0].evidence[0] = new_span(other);
    f.fails(&m, "graph_span");
    // A span on the old side of the same hunk, past its old range.
    let mut m = f.m.clone();
    let from = m.hunks.iter().find(|h| h.id == m.edges[0].from).unwrap();
    m.edges[0].evidence[1] = Span {
        file: from.file,
        side: SpanSide::Old,
        start: from.old_start + from.old_len,
        len: 1,
    };
    f.fails(&m, "graph_span");
}

/// A change to the evidence of an edge.
type Tamper = Box<dyn Fn(&mut Vec<Span>)>;

#[test]
fn a_moved_from_item_pair_must_be_old_in_the_from_hunk_and_new_in_the_to_hunk() {
    let f = rich();
    let at = kind_at(&f.m, EdgeKind::MovedFrom);
    let (from, to) = (
        f.m.hunks
            .iter()
            .find(|h| h.id == f.m.edges[at].from)
            .unwrap(),
        f.m.hunks.iter().find(|h| h.id == f.m.edges[at].to).unwrap(),
    );
    let tamper: Vec<(&str, Tamper)> = vec![
        (
            "odd length",
            Box::new(|e| {
                e.pop();
            }),
        ),
        ("empty", Box::new(|e| e.clear())),
        ("old side twice", Box::new(|e| e[1].side = SpanSide::Old)),
        ("new side twice", Box::new(|e| e[0].side = SpanSide::New)),
        ("swapped", Box::new(|e| e.swap(0, 1))),
        (
            "old span past the from hunk",
            Box::new({
                let end = from.old_start + from.old_len;
                move |e| e[0].start = end
            }),
        ),
        (
            "new span past the to hunk",
            Box::new({
                let end = to.new_start + to.new_len;
                move |e| e[1].start = end
            }),
        ),
        (
            "old span in the wrong file",
            Box::new({
                let other = to.file;
                move |e| e[0].file = other
            }),
        ),
        (
            "an item of one line",
            Box::new(|e| {
                e[0].len = 1;
                e[1].len = 1;
            }),
        ),
        ("an item of no line", Box::new(|e| e[0].len = 0)),
    ];
    for (name, f_tamper) in tamper {
        let mut m = f.m.clone();
        f_tamper(&mut m.edges[at].evidence);
        let got = f.fails(&m, "graph_span");
        assert!(got.starts_with("graph_span ("), "{name}: {got}");
    }
}

#[test]
fn evidence_total_must_cover_the_items_listed() {
    let f = rich();
    let at = kind_at(&f.m, EdgeKind::MovedFrom);
    assert_eq!(f.m.edges[at].evidence_total, 3);
    let mut m = f.m.clone();
    m.edges[at].evidence_total = 2;
    f.fails(&m, "graph_span");
    m.edges[at].evidence_total = 0;
    f.fails(&m, "graph_span");
    // More than listed is how the cap of 32 shows. It is the recompute's to
    // say whether it is true.
    let mut m = f.m.clone();
    m.edges[at].evidence_total = 4;
    f.recompute_fails(&m, "edges");
    // The same for a one-span edge.
    let mut m = f.m.clone();
    let g = kind_at(&m, EdgeKind::Governs);
    m.edges[g].evidence_total = 0;
    f.fails(&m, "graph_span");
}

#[test]
fn more_item_pairs_than_the_engine_keeps_is_graph_span() {
    // 100,000 items at most (R71), so 50,000 pairs at most in all.
    let f = rich();
    let at = kind_at(&f.m, EdgeKind::MovedFrom);
    let mut m = f.m.clone();
    m.edges[at].evidence_total = 50_001;
    f.fails(&m, "graph_span");
    m.edges[at].evidence_total = usize::MAX;
    f.fails(&m, "graph_span");
}

#[test]
fn an_edge_with_no_evidence_is_graph_span() {
    let f = docs();
    let mut m = f.m.clone();
    let at = kind_at(&m, EdgeKind::Governs);
    m.edges[at].evidence.clear();
    f.fails(&m, "graph_span");
}

#[test]
fn more_edges_than_the_hunks_allow_are_refused_before_any_edge_is_read() {
    // The cap is worked out from the hunks of the model (F3), not from
    // `max_hunks times 64` as it was.
    let f = group();
    let cap = honest_edge_bound(&f.m);
    let mut m = f.m.clone();
    // The first edge is also out of order: the count is read first.
    let dup = m.edges[0].clone();
    m.edges = vec![dup; cap + 1];
    let got = f.fails(&m, "graph_span");
    assert_eq!(
        got,
        format!("graph_span ({} edges, at most {cap})", cap + 1)
    );
    // At the cap the count is fine: the failure is the order.
    m.edges.pop();
    let got = f.fails(&m, "graph_order");
    assert!(got.starts_with("graph_order ("), "{got}");
}

/// The most edges an honest model can have, worked out here and not taken from
/// the code under test: one group edge and at most eight `governs` edges for
/// each hunk, and one `moved_from` edge for each item pair, where an item has
/// two lines or more and lies in the old range of one hunk, and one `defines`
/// edge at most for each hunk and symbol node, and at most 100,000 (R77), and
/// at most 64 `uses` edges from each symbol node, and at most 100,000 (R78), and
/// at most 16 `likely_covers` edges into each hunk, and at most 100,000 (R82).
fn honest_edge_bound(m: &Model) -> usize {
    let moves: usize = m.hunks.iter().map(|h| h.old_len / 2).sum();
    let symbols = m
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::ChangedSymbol | NodeKind::AffectedSymbol))
        .count();
    m.hunks.len() * 9
        + moves.min(50_000)
        + (symbols * m.hunks.len()).min(100_000)
        + (symbols * 64).min(100_000)
        + (m.hunks.len() * 16).min(100_000)
}

#[test]
fn the_edge_cap_comes_from_the_hunks_of_the_model_and_not_from_max_hunks() {
    // A flood: 11 edges for each hunk and one more. The first span of the first
    // edge is bad too, so a check that walks the edges would say so, and the
    // count is read first. `max_hunks` is no bigger than the hunks, as the
    // engine's own limit says, so a cap taken from it is the smaller one: the
    // honest case with `max_hunks` 1 is in `tests/graph.rs`.
    for f in [group(), rich(), docs()] {
        let mut m = f.m.clone();
        let opts = Options {
            max_hunks: m.hunks.len(),
            ..Options::default()
        };
        let cap = honest_edge_bound(&m);
        // Over 11 for each hunk, and over the bound: `rich` has hunks that
        // remove many lines, so its bound is the larger.
        let n = (m.hunks.len() * 11 + 1).max(cap + 1);
        let mut dup = m.edges[0].clone();
        dup.evidence[0].file = usize::MAX;
        m.edges = vec![dup; n];
        let got = f.fails_with(&m, &opts, "graph_span");
        assert_eq!(got, format!("graph_span ({n} edges, at most {cap})"));
        // At the bound the count is fine: the failure is the order.
        m.edges.truncate(cap);
        let got = f.fails_with(&m, &opts, "graph_order");
        assert!(got.starts_with("graph_order ("), "{got}");
    }
}

#[test]
fn a_huge_evidence_list_is_refused_by_its_length_before_any_span_is_read() {
    // The model has no JSON reader, so a list of 10,000,000 spans is not built:
    // 300,000 are, 9,600,000 bytes, which is enough to tell a check that reads
    // the length first from one that walks the spans. Span 0 is bad in its own
    // way (a file past the files), so a walk would fail with another message.
    let f = group();
    let mut m = f.m.clone();
    let bad = Span {
        file: usize::MAX,
        side: SpanSide::Old,
        start: usize::MAX,
        len: usize::MAX,
    };
    m.edges[0].evidence = vec![bad; 300_000];
    m.edges[0].evidence_total = 300_000;
    let got = f.fails(&m, "graph_span");
    assert_eq!(got, "graph_span (edge 0: 300000 spans, at most 64)");
    // The same for a moved_from edge, whose even length is not the problem.
    let r = rich();
    let mut m = r.m.clone();
    let at = kind_at(&m, EdgeKind::MovedFrom);
    m.edges[at].evidence = vec![bad; 300_000];
    m.edges[at].evidence_total = 32;
    let got = r.fails(&m, "graph_span");
    assert_eq!(
        got,
        format!("graph_span (edge {at}: 300000 spans, at most 64)")
    );
    // Exactly 64 spans is not too many: the failure is then the span itself.
    m.edges[at].evidence.truncate(64);
    let got = r.fails(&m, "graph_span");
    assert_eq!(got, format!("graph_span (edge {at}, span 0: file)"));
}

// ---- graph_doc ----

fn forged_node(path: &str) -> Node {
    let bytes = path.as_bytes();
    Node {
        kind: NodeKind::Doc,
        id: doc_id(bytes),
        path: escape_text(bytes),
        path_bytes_hex: bytes.iter().map(|b| format!("{b:02x}")).collect(),
        state: DocState::Unchanged,
        symbol: None,
        clause: None,
    }
}

#[test]
fn a_doc_id_must_be_the_hash_of_its_path_bytes() {
    let f = rich();
    let other = doc_id(b"CLAUDE.md");
    let mut flipped = f.m.nodes[0].id.clone();
    flipped.replace_range(..1, if flipped.starts_with('0') { "1" } else { "0" });
    for bad in [other, flipped, String::new(), "zz".to_owned()] {
        let mut m = f.m.clone();
        let old = m.nodes[0].id.clone();
        m.nodes[0].id = bad;
        // Keep the edges pointing at the node, so the id is the only lie.
        for e in m.edges.iter_mut().filter(|e| e.from == old) {
            e.from = m.nodes[0].id.clone();
        }
        m.edges.sort();
        f.fails(&m, "graph_doc");
    }
}

#[test]
fn a_doc_path_must_be_the_escape_of_its_bytes() {
    let f = rich();
    // The hex is not hex, or not the lowercase form, or not whole bytes.
    for bad in ["zz", "4147454E54532E6D64", "4147454e54532e6d6", ""] {
        let mut m = f.m.clone();
        m.nodes[0].path_bytes_hex = bad.to_owned();
        f.fails(&m, "graph_doc");
    }
    // The hex is other bytes (the id is theirs too, so only the text is wrong).
    let mut m = f.m.clone();
    let other = forged_node("CLAUDE.md");
    m.nodes[0].path_bytes_hex = other.path_bytes_hex;
    m.nodes[0].id = other.id.clone();
    for e in m.edges.iter_mut().filter(|e| e.kind == EdgeKind::Governs) {
        e.from = other.id.clone();
    }
    m.edges.sort();
    f.fails(&m, "graph_doc");
    // The text is not the escape of the bytes.
    let mut m = f.m.clone();
    m.nodes[0].path = "agents.md".to_owned();
    f.fails(&m, "graph_doc");
}

#[test]
fn a_doc_state_must_agree_with_the_files() {
    let f = docs();
    let states = [DocState::Unchanged, DocState::Modified, DocState::Deleted];
    for node in ["AGENTS.md", "CLAUDE.md", "a/AGENTS.md"] {
        let at = node_at(&f.m, node);
        for state in states {
            let mut m = f.m.clone();
            m.nodes[at].state = state;
            if state == f.m.nodes[at].state {
                f.passes(&m);
            } else {
                f.fails(&m, "graph_doc");
            }
        }
    }
}

#[test]
fn a_renamed_away_doc_is_deleted_and_an_edit_of_it_is_modified() {
    // A doc that is renamed in the diff has its old path deleted.
    let rules = TreeEnt::File(b"a rule that is long enough to match a rename\nsecond line\n");
    let f = fx(tree_scenario(
        &[(b"AGENTS.md", rules), (b"x.txt", TreeEnt::File(b"one\n"))],
        &[
            (b"AGENTS.md", None),
            (b"docs/AGENTS.md", Some(rules)),
            (b"x.txt", Some(TreeEnt::File(b"one\ntwo\n"))),
        ],
    ));
    let at = node_at(&f.m, "AGENTS.md");
    assert_eq!(f.m.nodes[at].state, DocState::Deleted);
    f.passes(&f.m);
    let mut m = f.m.clone();
    m.nodes[at].state = DocState::Modified;
    f.fails(&m, "graph_doc");
}

#[test]
fn a_node_that_no_edge_uses_is_graph_doc() {
    let f = rich();
    // A node that is right in every field and has no edge.
    let mut m = f.m.clone();
    m.nodes.push(forged_node("zz/AGENTS.md"));
    m.nodes.sort();
    f.fails(&m, "graph_doc");
    // And the same when it is the edges that go.
    let mut m = f.m.clone();
    m.edges.retain(|e| e.kind != EdgeKind::Governs);
    f.fails(&m, "graph_doc");
}

#[test]
fn more_nodes_than_edges_is_refused_by_count() {
    let f = rich();
    let mut m = f.m.clone();
    m.nodes = (0..1000)
        .map(|i| forged_node(&format!("d{i}/AGENTS.md")))
        .collect();
    m.nodes.sort();
    let got = f.fails(&m, "graph_doc");
    assert_eq!(
        got,
        format!("graph_doc (1000 nodes, {} edges)", f.m.edges.len())
    );
}

// ---- graph_move_bytes ----

#[test]
fn item_pairs_whose_bytes_differ_are_graph_move_bytes() {
    let f = rich();
    let at = kind_at(&f.m, EdgeKind::MovedFrom);
    // Swap the new spans of the first two pairs: each is a whole item inside
    // the to hunk, and they are not the same bytes.
    let mut m = f.m.clone();
    m.edges[at].evidence.swap(1, 3);
    let got = f.fails(&m, "graph_move_bytes");
    assert!(got.starts_with("graph_move_bytes ("), "{got}");
    // A span moved down one line: still inside the hunk, no longer the item.
    let mut m = f.m.clone();
    m.edges[at].evidence[1].start += 1;
    f.fails(&m, "graph_move_bytes");
    // A span that is one line shorter on one side only.
    let mut m = f.m.clone();
    m.edges[at].evidence[0].len -= 1;
    f.fails(&m, "graph_move_bytes");
}

#[test]
fn a_blob_over_the_cap_has_its_byte_check_skipped_and_does_not_fail() {
    let f = rich();
    let at = kind_at(&f.m, EdgeKind::MovedFrom);
    let repo = Repo::open(f.s.repo.path()).unwrap();
    let tiny = Options {
        max_blob_bytes: 1,
        ..Options::default()
    };
    let big = Options::default();
    // The honest model, and a forged one: with the cap the blobs are not
    // reachable, so nothing is said; without it the forgery is found.
    graph_checks::check_graph_bytes(&repo, &f.m, &tiny).expect("honest");
    graph_checks::check_graph_bytes(&repo, &f.m, &big).expect("honest");
    let mut m = f.m.clone();
    m.edges[at].evidence.swap(1, 3);
    graph_checks::check_graph_bytes(&repo, &m, &tiny).expect("skipped, not failed");
    assert!(graph_checks::check_graph_bytes(&repo, &m, &big).is_err());
}

// ---- what the independent checks leave to the recompute ----

#[test]
fn a_removed_edge_fails_the_recompute() {
    let f = group();
    let mut m = f.m.clone();
    m.edges.remove(2);
    f.recompute_fails(&m, "edges");
}

#[test]
fn a_removed_governs_edge_that_leaves_the_node_in_use_fails_the_recompute() {
    let f = rich();
    let mut m = f.m.clone();
    let at = kind_at(&m, EdgeKind::Governs);
    m.edges.remove(at);
    f.recompute_fails(&m, "edges");
}

#[test]
fn an_added_edge_fails_the_recompute() {
    let f = group();
    let mut m = f.m.clone();
    let (other, rep) = (hunk_of(&m, "calls/other.rs"), m.edges[0].to.clone());
    let rep_hunk = m.hunks.iter().find(|h| h.id == rep).unwrap();
    let edge = Edge::new(
        EdgeKind::DeviatesFrom,
        other.id.clone(),
        rep.clone(),
        Provenance::Approximate,
        vec![new_span(other), new_span(rep_hunk)],
        2,
        None,
    )
    .expect("an edge");
    let (nodes, edges) = finish(m.nodes.clone(), [m.edges.clone(), vec![edge]].concat());
    m.nodes = nodes;
    m.edges = edges;
    // The edge joins two hunks, so a forger who wants the independent checks to
    // pass joins their cohorts too (R92).
    let m = with_cohorts(m);
    f.recompute_fails(&m, "edges");
}

#[test]
fn an_added_node_with_its_edge_fails_the_recompute() {
    let f = rich();
    let mut m = f.m.clone();
    let node = forged_node("zz/AGENTS.md");
    let h = m.hunks[0].clone();
    // Hunk 0 has no new lines: its span is on the old side (R72).
    let own = crate::model::graph::hunk_span(&h, &m.files);
    let edge = Edge::new(
        EdgeKind::Governs,
        node.id.clone(),
        h.id.clone(),
        Provenance::Deterministic,
        vec![own],
        1,
        Some(Scope::Directory),
    )
    .expect("an edge");
    m.nodes.push(node);
    let (nodes, edges) = finish(m.nodes.clone(), [m.edges.clone(), vec![edge]].concat());
    m.nodes = nodes;
    m.edges = edges;
    f.recompute_fails(&m, "nodes");
}

#[test]
fn a_node_with_no_edge_is_refused_before_the_recompute() {
    let f = rich();
    let mut m = f.m.clone();
    m.nodes.push(forged_node("zz/AGENTS.md"));
    m.nodes.sort();
    f.fails(&m, "graph_doc");
}

#[test]
fn a_changed_incomplete_fails_the_recompute() {
    let f = rich();
    let mut m = f.m.clone();
    m.graph.incomplete = vec!["move_items".to_owned()];
    f.recompute_fails(&m, "graph");
}

#[test]
fn a_part_before_the_graph_keeps_its_name_in_the_recompute_message() {
    let f = rich();
    let mut m = f.m.clone();
    m.hunks[0].fingerprint = "00".to_owned();
    let got = message(check_conservation(f.s.repo.path(), &m, &Options::default()));
    assert_eq!(got, "recompute (hunks)");
}

// ---- symbol nodes and `defines` edges (M1.5b Task 31, R77) ----
//
// Task 34 added the symbol-specific checks (`graph_symbol`, below). These tests pin what
// Task 31 extended: a well-formed symbol node and `defines` edge pass, and the
// checks that already exist refuse the malformed ones.

const RS_OLD: &str = "fn alpha() {\n    one();\n}\n";
const RS_NEW: &str = "fn alpha() {\n    uno();\n}\n";

/// A doc, and two Rust files that each change one function: nodes in order
/// `doc`, then two `changed_symbol`; edges `governs` x2, then `defines` x2.
fn symbols() -> Fx {
    let mut repo = RepoBuilder::new();
    repo.write("AGENTS.md", b"rules\n");
    repo.write("a.rs", RS_OLD.as_bytes());
    repo.write("b.rs", RS_OLD.replace("alpha", "beta").as_bytes());
    let base = repo.commit("base");
    repo.write("a.rs", RS_NEW.as_bytes());
    repo.write("b.rs", RS_NEW.replace("alpha", "beta").as_bytes());
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

fn symbol_node(m: &Model, name: &str) -> usize {
    m.nodes
        .iter()
        .position(|n| n.symbol.as_ref().is_some_and(|s| s.name == name))
        .unwrap_or_else(|| panic!("no symbol {name}"))
}

/// The model with the cohorts the engine would give its nodes and edges: a
/// forged edge that joins hunks is paired with the join, so `graph_cohort` has
/// nothing to say and the recompute is the check that speaks.
fn with_cohorts(mut m: Model) -> Model {
    let ids: Vec<&str> = m.hunks.iter().map(|h| h.id.as_str()).collect();
    m.cohorts = crate::model::cohorts_of(&ids, &m.nodes, &m.edges);
    m
}

fn sorted(mut m: Model) -> Model {
    m.edges.sort();
    m.nodes.sort();
    m
}

#[test]
fn an_honest_symbol_model_passes_and_has_the_expected_shape() {
    let f = symbols();
    let kinds: Vec<NodeKind> = f.m.nodes.iter().map(|n| n.kind).collect();
    assert_eq!(
        kinds,
        [
            NodeKind::Doc,
            NodeKind::ChangedSymbol,
            NodeKind::ChangedSymbol
        ]
    );
    let edges: Vec<EdgeKind> = f.m.edges.iter().map(|e| e.kind).collect();
    assert_eq!(
        edges,
        [
            EdgeKind::Governs,
            EdgeKind::Governs,
            EdgeKind::Defines,
            EdgeKind::Defines
        ]
    );
    f.passes(&f.m);
}

#[test]
fn a_defines_edge_must_run_from_a_hunk_to_a_changed_symbol() {
    let f = symbols();
    let first = kind_at(&f.m, EdgeKind::Defines);
    let doc = f.m.nodes[node_at(&f.m, "AGENTS.md")].id.clone();
    let hunks: Vec<String> = f.m.hunks.iter().map(|h| h.id.clone()).collect();
    let own_to = f.m.edges[first].to.clone();
    let other_node =
        f.m.nodes
            .iter()
            .find(|n| n.kind == NodeKind::ChangedSymbol && n.id != own_to)
            .expect("another symbol node")
            .id
            .clone();
    let own_from = f.m.edges[first].from.clone();
    let other_hunk = hunks
        .iter()
        .find(|h| **h != own_from)
        .expect("another hunk")
        .clone();
    for (what, from, to) in [
        ("to a doc node", own_from.clone(), doc.clone()),
        ("to a hunk", own_from.clone(), other_hunk.clone()),
        ("to nothing", own_from.clone(), "00".to_owned()),
        ("from a doc node", doc.clone(), own_to.clone()),
        ("from a symbol node", other_node.clone(), own_to.clone()),
        ("from nothing", "00".to_owned(), own_to.clone()),
    ] {
        let mut m = f.m.clone();
        m.edges[first].from = from;
        m.edges[first].to = to;
        let got = f.fails(&sorted(m), "graph_endpoint");
        assert!(got.starts_with("graph_endpoint ("), "{what}: {got}");
    }
    // A hunk-to-hunk or doc-to-hunk edge of another kind never ends at a symbol.
    let mut m = f.m.clone();
    let g = kind_at(&m, EdgeKind::Governs);
    m.edges[g].to = own_to.clone();
    f.fails(&sorted(m), "graph_endpoint");
    // A `governs` edge runs from a doc node, not from a symbol node.
    let mut m = f.m.clone();
    m.edges[g].from = other_node;
    f.fails(&sorted(m), "graph_endpoint");
}

// ---- `uses` edges (M1.5b Task 32, R78, R80) ----
//
// Task 32 replaces `a_uses_edge_is_refused_until_a_stage_emits_it`, which pinned
// the placeholder that refused every `uses` edge until a stage emitted one. A
// stage emits them now, so the tests below pin the checks that took its place.

const USES_OLD: &str = "fn alpha() -> u8 {\n    1\n}\n\nfn caller() {\n    alpha();\n}\n";
const USES_NEW: &str = "fn alpha() -> u8 {\n    2\n}\n\nfn caller() {\n    alpha();\n}\n";

/// `alpha` changes and `caller` calls it, so `caller` is an affected symbol; `beta`
/// changes in another file. Nodes in order: changed `alpha`, changed `beta`, then
/// the affected `caller`. Edges: two `defines` and one `uses`, `caller` to `alpha`.
fn uses_fx() -> Fx {
    let mut repo = RepoBuilder::new();
    repo.write("a.rs", USES_OLD.as_bytes());
    repo.write("b.rs", RS_OLD.replace("alpha", "beta").as_bytes());
    let base = repo.commit("base");
    repo.write("a.rs", USES_NEW.as_bytes());
    repo.write("b.rs", RS_NEW.replace("alpha", "beta").as_bytes());
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

fn id_of(m: &Model, name: &str) -> String {
    m.nodes[symbol_node(m, name)].id.clone()
}

/// A `uses` edge with one span on the new side of file `file`.
fn uses_between(from: &str, to: &str, p: Provenance, file: usize) -> Edge {
    Edge::new(
        EdgeKind::Uses,
        from.to_owned(),
        to.to_owned(),
        p,
        vec![Span {
            file,
            side: SpanSide::New,
            start: 5,
            len: 1,
        }],
        1,
        None,
    )
    .expect("a uses edge builds")
}

/// A `uses` edge to `beta`, with the span the check of the text accepts: line 0 of
/// `b.rs`, which is `fn beta() {` (Task 34: the line of a use holds the name of the
/// target, so a forged edge to `beta` cannot point at a line of `a.rs`).
fn use_of_beta(m: &Model, from: &str, to: &str, p: Provenance) -> Edge {
    let file = m
        .files
        .iter()
        .position(|f| f.new_path.as_deref() == Some("b.rs"))
        .expect("b.rs");
    let mut e = uses_between(from, to, p, file);
    e.evidence[0].start = 0;
    e
}

#[test]
fn an_honest_uses_model_passes_and_has_the_expected_shape() {
    let f = uses_fx();
    let kinds: Vec<NodeKind> = f.m.nodes.iter().map(|n| n.kind).collect();
    assert_eq!(
        kinds,
        [
            NodeKind::ChangedSymbol,
            NodeKind::ChangedSymbol,
            NodeKind::AffectedSymbol
        ]
    );
    let edges: Vec<EdgeKind> = f.m.edges.iter().map(|e| e.kind).collect();
    assert_eq!(
        edges,
        [EdgeKind::Defines, EdgeKind::Defines, EdgeKind::Uses]
    );
    let u = &f.m.edges[kind_at(&f.m, EdgeKind::Uses)];
    assert_eq!(u.from, id_of(&f.m, "caller"));
    assert_eq!(u.to, id_of(&f.m, "alpha"));
    assert_eq!(u.provenance, Provenance::Approximate);
    assert_eq!((u.evidence.len(), u.evidence_total), (1, 1));
    f.passes(&f.m);
}

#[test]
fn a_uses_edge_runs_from_a_symbol_node_to_a_changed_symbol() {
    let f = uses_fx();
    let (alpha, beta, caller) = (
        id_of(&f.m, "alpha"),
        id_of(&f.m, "beta"),
        id_of(&f.m, "caller"),
    );
    let hunk = f.m.hunks[0].id.clone();
    let own = kind_at(&f.m, EdgeKind::Uses);
    // Changed to changed, and affected to changed, are shaped right: only the
    // recompute knows whether the edge should exist.
    for from in [&alpha, &caller] {
        let mut m = f.m.clone();
        m.edges
            .push(use_of_beta(&m, from, &beta, Provenance::Inferred));
        f.independent(&sorted(m), &Options::default())
            .unwrap_or_else(|e| panic!("{from}: {e}"));
    }
    for (what, from, to) in [
        ("from a hunk", hunk.clone(), alpha.clone()),
        ("to a hunk", caller.clone(), hunk.clone()),
        ("to an affected symbol", alpha.clone(), caller.clone()),
        ("from nothing", "00".to_owned(), alpha.clone()),
        ("to nothing", caller.clone(), "00".to_owned()),
        ("between two hunks", hunk.clone(), f.m.hunks[1].id.clone()),
    ] {
        let mut m = f.m.clone();
        m.edges[own].from = from;
        m.edges[own].to = to;
        let got = f.fails(&sorted(m), "graph_endpoint");
        assert!(got.starts_with("graph_endpoint ("), "{what}: {got}");
    }
}

#[test]
fn a_uses_edge_is_approximate_or_inferred_and_never_deterministic() {
    let f = uses_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    for (p, ok) in [
        (Provenance::Approximate, true),
        (Provenance::Inferred, true),
        (Provenance::Deterministic, false),
    ] {
        let mut m = f.m.clone();
        m.edges[at].provenance = p;
        if ok {
            f.independent(&m, &Options::default())
                .unwrap_or_else(|e| panic!("{p:?}: {e}"));
        } else {
            f.fails(&m, "graph_provenance");
        }
    }
}

#[test]
fn a_uses_edge_to_itself_is_graph_self_edge() {
    let f = uses_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    let mut m = f.m.clone();
    m.edges[at].to = m.edges[at].from.clone();
    f.fails(&m, "graph_self_edge");
}

#[test]
fn a_node_has_at_most_64_uses_edges_in_each_direction_counted_before_any_edge_is_read() {
    let f = uses_fx();
    let caller = id_of(&f.m, "caller");
    let alpha = id_of(&f.m, "alpha");
    let file = f.m.hunks[0].file;
    let many = |n: usize, out: bool| -> Model {
        let mut m = f.m.clone();
        // Out of order and into nothing: a check that reads the edges first says
        // another code. The count is read first.
        for i in 0..n {
            let other = format!("{i:064x}");
            let e = if out {
                uses_between(&caller, &other, Provenance::Inferred, file)
            } else {
                uses_between(&other, &alpha, Provenance::Inferred, file)
            };
            m.edges.push(e);
        }
        m
    };
    for out in [true, false] {
        // The honest edge and 63 more make 64: the count is not the failure,
        // the order is.
        let got = f.fails(&many(63, out), "graph_order");
        assert!(got.starts_with("graph_order ("), "{out}: {got}");
        // 65 is one too many.
        let got = f.fails(&many(64, out), "graph_edge_count");
        assert!(
            got.contains(if out { "from a node" } else { "to a node" }),
            "{out}: {got}"
        );
    }
    // The `defines` edges are not counted: a node has as many as the hunks give.
    let at = kind_at(&f.m, EdgeKind::Defines);
    let mut m = f.m.clone();
    m.edges = vec![m.edges[at].clone(); 70];
    let got = f.fails(&m, "graph_order");
    assert!(got.starts_with("graph_order ("), "{got}");
}

#[test]
fn the_edge_cap_adds_64_uses_edges_for_each_symbol_node() {
    let f = uses_fx();
    // 3 symbol nodes, 2 hunks: 2 * 9 + 3 * 2 + 3 * 64 + 2 * 16 in all.
    let cap = f.m.hunks.len() * 9 + 3 * f.m.hunks.len() + 3 * 64 + 16 * f.m.hunks.len();
    assert_eq!(cap, honest_edge_bound(&f.m));
    // A `defines` edge over and over: the `uses` edges are counted for each node
    // before the order is read, and a copy of one would say `graph_edge_count`.
    let at = kind_at(&f.m, EdgeKind::Defines);
    let mut m = f.m.clone();
    m.edges = vec![m.edges[at].clone(); cap + 1];
    let got = f.fails(&m, "graph_span");
    assert_eq!(
        got,
        format!("graph_span ({} edges, at most {cap})", cap + 1)
    );
    // At the cap the count is fine: the failure is the order.
    m.edges.pop();
    let got = f.fails(&m, "graph_order");
    assert!(got.starts_with("graph_order ("), "{got}");
}

#[test]
fn a_uses_edge_keeps_its_evidence_to_the_total_and_to_32() {
    let f = uses_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    let file = f.m.hunks[0].file;
    let span = Span {
        file,
        side: SpanSide::New,
        start: 5,
        len: 1,
    };
    let with = |spans: Vec<Span>, total: usize| -> Model {
        let mut m = f.m.clone();
        m.edges[at].evidence = spans;
        m.edges[at].evidence_total = total;
        m
    };
    // 32 of 100 is the engine's own shape, and so is none of an unchanged file.
    f.independent(&with(vec![span; 32], 100), &Options::default())
        .expect("32 of 100");
    f.independent(&with(vec![span; 3], 3), &Options::default())
        .expect("3 of 3");
    f.independent(&with(Vec::new(), 4), &Options::default())
        .expect("no span for sites in unchanged files");
    // More spans than the total, more than 32, or a total of 0.
    for (what, spans, total) in [
        ("more than the total", vec![span; 2], 1),
        ("more than 32", vec![span; 33], 100),
        ("a total of 0", Vec::new(), 0),
    ] {
        let got = f.fails(&with(spans, total), "graph_span");
        assert!(got.starts_with("graph_span ("), "{what}: {got}");
    }
    // The span itself: a file past the files, the old side, more than one line.
    for (what, bad) in [
        ("on no file", Span { file: 99, ..span }),
        (
            "on the old side",
            Span {
                side: SpanSide::Old,
                ..span
            },
        ),
        ("two lines", Span { len: 2, ..span }),
        ("no line", Span { len: 0, ..span }),
    ] {
        let got = f.fails(&with(vec![bad], 1), "graph_span");
        assert!(got.starts_with("graph_span ("), "{what}: {got}");
    }
}

#[test]
fn ten_million_spans_on_a_uses_edge_are_refused_by_their_length() {
    // The model has no JSON reader, so a list of 10,000,000 spans is not built:
    // 300,000 are, which tells a check that reads the length first from one that
    // walks the spans. Span 0 is bad in its own way.
    let f = uses_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    let bad = Span {
        file: usize::MAX,
        side: SpanSide::Old,
        start: usize::MAX,
        len: usize::MAX,
    };
    let mut m = f.m.clone();
    m.edges[at].evidence = vec![bad; 300_000];
    m.edges[at].evidence_total = 10_000_000;
    let got = f.fails(&m, "graph_span");
    assert_eq!(
        got,
        format!("graph_span (edge {at}: 300000 spans, at most 32)")
    );
}

#[test]
fn a_removed_uses_edge_with_its_node_fails_the_recompute() {
    let f = uses_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    let mut m = f.m.clone();
    let from = m.edges[at].from.clone();
    m.edges.remove(at);
    m.nodes.retain(|n| n.id != from);
    f.recompute_fails(&m, "nodes");
}

#[test]
fn an_added_uses_edge_or_a_changed_provenance_fails_the_recompute() {
    let f = uses_fx();
    let (alpha, beta) = (id_of(&f.m, "alpha"), id_of(&f.m, "beta"));
    let mut m = f.m.clone();
    m.edges
        .push(use_of_beta(&m, &alpha, &beta, Provenance::Inferred));
    f.recompute_fails(&sorted(m), "edges");
    let at = kind_at(&f.m, EdgeKind::Uses);
    let mut m = f.m.clone();
    m.edges[at].provenance = Provenance::Inferred;
    f.recompute_fails(&m, "edges");
    // The evidence counts too.
    let mut m = f.m.clone();
    m.edges[at].evidence_total = 2;
    f.recompute_fails(&m, "edges");
}

#[test]
fn the_uses_incomplete_codes_are_known_and_shaped_by_the_checks() {
    let f = uses_fx();
    let known = [
        "uses_candidates",
        "uses_edges",
        "uses_edges_per_node",
        "uses_records",
    ];
    let mut m = f.m.clone();
    m.graph.incomplete = known.map(str::to_owned).to_vec();
    f.recompute_fails(&m, "graph");
}

#[test]
fn the_unchanged_scan_incomplete_codes_are_known_and_shaped_by_the_checks() {
    let f = uses_fx();
    // The five codes of the unchanged-file scan (R79, R81) pass the checks that
    // read the model alone, and the recompute says they are not true here.
    let known = [
        "uses_bytes",
        "uses_files",
        "uses_parse_budget",
        "uses_paths",
        "uses_unparsed",
    ];
    let mut m = f.m.clone();
    m.graph.incomplete = known.map(str::to_owned).to_vec();
    f.recompute_fails(&m, "graph");
    // Each is one of the 17 known codes alone, and out of order is refused.
    m.graph.incomplete = vec!["uses_unparsed".to_owned(), "uses_bytes".to_owned()];
    f.fails(&m, "graph_order");
}

/// `alpha` changes in `a.rs`, and `caller` in the unchanged `c.rs` calls it: an
/// edge whose use site is in a file that has no entry in `files` (R79).
fn unchanged_fx() -> Fx {
    let mut repo = RepoBuilder::new();
    repo.write("a.rs", b"fn alpha() -> u8 {\n    1\n}\n");
    repo.write("c.rs", b"fn caller() {\n    alpha();\n}\n");
    let base = repo.commit("base");
    repo.write("a.rs", b"fn alpha() -> u8 {\n    2\n}\n");
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

#[test]
fn an_edge_from_an_unchanged_file_has_no_span_and_the_checks_hold() {
    let f = unchanged_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    let e = &f.m.edges[at];
    assert!(e.evidence.is_empty());
    assert_eq!(e.evidence_total, 1);
    assert_eq!(f.m.nodes[symbol_node(&f.m, "caller")].path, "c.rs");
    assert_eq!(f.m.files.len(), 1, "the unchanged file has no entry");
    f.passes(&f.m);
    // The spans stay within min(total, 32), and the total stays at 1 or more.
    let file = f.m.hunks[0].file;
    let span = Span {
        file,
        side: SpanSide::New,
        start: 1,
        len: 1,
    };
    for (what, spans, total) in [
        ("more spans than the total", vec![span; 2], 1),
        ("33 spans", vec![span; 33], 100),
        ("a total of 0", Vec::new(), 0),
    ] {
        let mut m = f.m.clone();
        m.edges[at].evidence = spans;
        m.edges[at].evidence_total = total;
        let got = f.fails(&m, "graph_span");
        assert!(got.starts_with("graph_span ("), "{what}: {got}");
    }
}

#[test]
fn a_removed_or_moved_unchanged_file_edge_fails_the_recompute() {
    let f = unchanged_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    // The edge and its node dropped: the engine would have made them.
    let mut m = f.m.clone();
    let from = m.edges[at].from.clone();
    m.edges.remove(at);
    m.nodes.retain(|n| n.id != from);
    f.recompute_fails(&m, "nodes");
    // The node says another path: the escape and hex agree, the engine does not.
    let mut m = f.m.clone();
    let i = symbol_node(&m, "caller");
    m.nodes[i].path = escape_text(b"d.rs");
    m.nodes[i].path_bytes_hex = crate::model::graph::hex(b"d.rs");
    f.recompute_fails(&m, "nodes");
}

#[test]
fn a_defines_edge_may_be_deterministic_or_approximate_and_never_inferred() {
    let f = symbols();
    let at = kind_at(&f.m, EdgeKind::Defines);
    for (p, ok) in [
        (Provenance::Deterministic, true),
        (Provenance::Approximate, true),
        (Provenance::Inferred, false),
    ] {
        let mut m = f.m.clone();
        m.edges[at].provenance = p;
        if ok {
            // Shaped right: only the recompute knows it is the wrong word.
            f.independent(&m, &Options::default())
                .unwrap_or_else(|e| panic!("{p:?}: {e}"));
        } else {
            f.fails(&m, "graph_provenance");
        }
    }
}

#[test]
fn a_symbol_node_needs_its_fields_and_a_doc_node_must_not_have_them() {
    let f = symbols();
    let at = symbol_node(&f.m, "alpha");
    // A symbol node with no fields.
    let mut m = f.m.clone();
    m.nodes[at].symbol = None;
    f.fails(&sorted(m), "graph_doc");
    // A doc node with the fields of a symbol.
    let mut m = f.m.clone();
    let doc = node_at(&m, "AGENTS.md");
    m.nodes[doc].symbol = m.nodes[at].symbol.clone();
    f.fails(&sorted(m), "graph_doc");
    // A symbol node with a doc's states, or none of the symbol ones.
    let mut m = f.m.clone();
    m.nodes[at].state = DocState::Deleted;
    f.fails(&sorted(m), "graph_doc");
}

#[test]
fn a_symbol_path_must_be_the_escape_of_its_bytes_and_a_symbol_node_needs_an_edge() {
    let f = symbols();
    let at = symbol_node(&f.m, "alpha");
    for bad in ["zz", "", "4147454E54532E6D64"] {
        let mut m = f.m.clone();
        m.nodes[at].path_bytes_hex = bad.to_owned();
        f.fails(&m, "graph_doc");
    }
    let mut m = f.m.clone();
    m.nodes[at].path = "other.rs".to_owned();
    f.fails(&m, "graph_doc");
    // Without its `defines` edge a symbol node is used by nothing.
    let mut m = f.m.clone();
    let id = m.nodes[at].id.clone();
    m.edges.retain(|e| e.to != id);
    f.fails(&m, "graph_doc");
}

#[test]
fn a_symbol_edge_must_keep_its_evidence_inside_its_hunk() {
    let f = symbols();
    let at = kind_at(&f.m, EdgeKind::Defines);
    let hunk =
        f.m.hunks
            .iter()
            .find(|h| h.id == f.m.edges[at].from)
            .expect("hunk")
            .clone();
    // The span moved past the hunk, onto the other side, or onto another file.
    for (what, span) in [
        (
            "past the hunk",
            Span {
                start: hunk.new_start + 9,
                ..new_span(&hunk)
            },
        ),
        (
            "on the old side",
            Span {
                side: SpanSide::Old,
                ..new_span(&hunk)
            },
        ),
        (
            "on another file",
            Span {
                file: 1 - hunk.file,
                ..new_span(&hunk)
            },
        ),
        (
            "on no file",
            Span {
                file: 99,
                ..new_span(&hunk)
            },
        ),
    ] {
        let mut m = f.m.clone();
        m.edges[at].evidence = vec![span];
        let got = f.fails(&m, "graph_span");
        assert!(got.starts_with("graph_span ("), "{what}: {got}");
    }
    // No evidence at all.
    let mut m = f.m.clone();
    m.edges[at].evidence.clear();
    f.fails(&m, "graph_span");
}

#[test]
fn the_edge_cap_counts_defines_edges_by_the_symbol_nodes_and_hunks() {
    let f = symbols();
    // Two hunks, two symbol nodes: at most hunks * 9 + 2 * 2 + 16 * hunks edges of the other
    // kinds, and 2 * 64 of `uses` (R78, R80). A model with more is refused by
    // count, before any edge is read.
    let mut m = f.m.clone();
    let at = kind_at(&m, EdgeKind::Defines);
    let cap =
        m.hunks.len() * 9 + m.nodes.len() * m.hunks.len() + m.nodes.len() * 64 + m.hunks.len() * 16;
    m.edges = vec![m.edges[at].clone(); cap + 10];
    let got = f.fails(&m, "graph_span");
    assert!(got.contains("edges, at most"), "{got}");
    // With no symbol node the extra room is not there.
    let d = docs();
    let before: usize =
        d.m.hunks.len() * (9 + 16) + d.m.hunks.iter().map(|h| h.old_len / 2).sum::<usize>();
    let mut m = d.m.clone();
    let any = m.edges[0].clone();
    m.edges = vec![any; before + 1];
    let got = d.fails(&m, "graph_span");
    assert!(got.contains(&format!("at most {before}")), "{got}");
}

#[test]
fn the_new_incomplete_codes_are_known_and_a_removed_edge_or_node_fails_the_recompute() {
    let f = symbols();
    let known = [
        "symbols_links",
        "symbols_names",
        "symbols_nodes",
        "symbols_walk",
    ];
    let mut m = f.m.clone();
    m.graph.incomplete = known.map(str::to_owned).to_vec();
    f.recompute_fails(&m, "graph");
    // A `defines` edge dropped, with its node (the independent checks pass).
    let mut m = f.m.clone();
    let at = kind_at(&m, EdgeKind::Defines);
    let id = m.edges[at].to.clone();
    m.edges.remove(at);
    m.nodes.retain(|n| n.id != id);
    f.recompute_fails(&m, "nodes");
    // A `defines` edge from another hunk to the same node.
    let mut m = f.m.clone();
    let at = kind_at(&m, EdgeKind::Defines);
    let other = m
        .hunks
        .iter()
        .find(|h| h.id != m.edges[at].from)
        .expect("hunk")
        .clone();
    let mut e = m.edges[at].clone();
    e.from = other.id.clone();
    e.evidence = vec![new_span(&other)];
    m.edges.push(e);
    // Two hunks of one symbol are one cohort (R88): the forger joins them.
    let m = with_cohorts(sorted(m));
    f.recompute_fails(&m, "edges");
}

// ---- the symbol checks and the text of a use (M1.5b Task 34, R80) ----
//
// `graph_symbol` reads the model alone, except for what needs the text of the
// file: the range of a symbol, its id and the line of a use. Those run with the
// blobs of step 4 (`check_graph_bytes`). The Rust enums close the sets of
// `symbol_kind`, `side`, `state` and `lang` in a model of Rust types (no model
// is parsed from text), so an unknown value cannot be built; what stays to check
// is that the values agree with each other and with the path.

use super::graph_checks::Caps;
use crate::model::graph::{
    Language, MAX_SYMBOL_NODES, MAX_TEST_NODES, SymKind, SymbolFields, hex, symbol_id,
};

/// The model passes the checks of the model alone (no blob is read).
fn graph_only(m: &Model) -> Result<(), Error> {
    graph_checks::check_graph(m)
}

fn fields(n: &mut Node) -> &mut SymbolFields {
    n.symbol.as_mut().expect("a symbol node")
}

fn set_path(n: &mut Node, path: &[u8]) {
    n.path = escape_text(path);
    n.path_bytes_hex = hex(path);
}

fn set_name(n: &mut Node, name: &[u8]) {
    let s = fields(n);
    s.name = escape_text(name);
    s.name_bytes_hex = hex(name);
}

/// The model with the node of `name` changed, sorted, and the edges that end or
/// start at it following a new id.
fn retouch(m: &Model, name: &str, change: impl FnOnce(&mut Node)) -> Model {
    let mut m = m.clone();
    let at = symbol_node(&m, name);
    let old = m.nodes[at].id.clone();
    change(&mut m.nodes[at]);
    let new = m.nodes[at].id.clone();
    for e in &mut m.edges {
        if e.from == old {
            e.from = new.clone();
        }
        if e.to == old {
            e.to = new.clone();
        }
    }
    sorted(m)
}

/// `message` is the text after the code, in the parentheses.
fn says(got: String, code: &str, what: &str) {
    assert_eq!(got, format!("{code} ({what})"));
}

/// The index of the node with this id.
fn node_by_id(m: &Model, id: &str) -> usize {
    m.nodes
        .iter()
        .position(|n| n.id == id)
        .unwrap_or_else(|| panic!("no node {id}"))
}

/// `alpha` is removed and `gamma` is added (a rename), and `caller` uses the old
/// name. Old text 7 lines, new text 5. Nodes: `alpha` (removed, old side, lines
/// 0 to 2), `gamma` (added, new side, line 0) and `caller` (affected, new side).
/// Edges: two `defines`, and `caller` uses `alpha` on new line 3.
const RN_OLD: &str = "fn alpha() {\n    one();\n}\n\nfn caller() {\n    alpha();\n}\n";
const RN_NEW: &str = "fn gamma() { one(); }\n\nfn caller() {\n    alpha();\n}\n";

fn rename_fx() -> Fx {
    let mut repo = RepoBuilder::new();
    repo.write("a.rs", RN_OLD.as_bytes());
    let base = repo.commit("base");
    repo.write("a.rs", RN_NEW.as_bytes());
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

fn forged_symbol(i: usize, kind: NodeKind, state: DocState) -> Node {
    let name = format!("f{i}");
    Node {
        kind,
        id: format!("{i:064x}"),
        path: "a.rs".to_owned(),
        path_bytes_hex: hex(b"a.rs"),
        state,
        symbol: Some(SymbolFields {
            name_bytes_hex: hex(name.as_bytes()),
            name,
            symbol_kind: SymKind::Function,
            lang: Language::Rust,
            side: SpanSide::New,
            start: 0,
            len: 1,
        }),
        clause: None,
    }
}

#[test]
fn the_symbol_fixtures_have_the_shapes_the_tests_below_rely_on() {
    let f = symbols();
    let n = &f.m.nodes[symbol_node(&f.m, "alpha")];
    let s = n.symbol.as_ref().expect("fields");
    assert_eq!(
        (s.start, s.len, s.side, s.lang, s.symbol_kind),
        (0, 3, SpanSide::New, Language::Rust, SymKind::Function)
    );
    f.passes(&f.m);
    let r = rename_fx();
    let s = |name: &str| {
        r.m.nodes[symbol_node(&r.m, name)]
            .symbol
            .clone()
            .expect("fields")
    };
    assert_eq!(
        (s("alpha").side, s("alpha").start, s("alpha").len),
        (SpanSide::Old, 0, 3)
    );
    assert_eq!(
        r.m.nodes[symbol_node(&r.m, "alpha")].state,
        DocState::Removed
    );
    assert_eq!(r.m.nodes[symbol_node(&r.m, "gamma")].state, DocState::Added);
    assert_eq!(s("gamma").side, SpanSide::New);
    let u = &r.m.edges[kind_at(&r.m, EdgeKind::Uses)];
    assert_eq!(u.from, id_of(&r.m, "caller"));
    assert_eq!(u.to, id_of(&r.m, "alpha"));
    assert_eq!(
        u.evidence,
        [Span {
            file: 0,
            side: SpanSide::New,
            start: 3,
            len: 1
        }]
    );
    r.passes(&r.m);
}

// ---- graph_symbol: the id ----

#[test]
fn a_symbol_id_that_is_not_the_hash_of_its_fields_is_graph_symbol() {
    let f = symbols();
    let flipped = {
        let mut id = f.m.nodes[symbol_node(&f.m, "alpha")].id.clone();
        id.replace_range(..1, if id.starts_with('0') { "1" } else { "0" });
        id
    };
    let a = |lang, side, path: &[u8], kind, name: &[u8]| symbol_id(lang, side, path, kind, name, 0);
    let (r, n) = (Language::Rust, SpanSide::New);
    let f_ = SymKind::Function;
    let wrong = [
        ("a flipped digit", flipped),
        ("all zeros", "0".repeat(64)),
        ("another kind", a(r, n, b"a.rs", SymKind::Struct, b"alpha")),
        ("another side", a(r, SpanSide::Old, b"a.rs", f_, b"alpha")),
        ("another path", a(r, n, b"b.rs", f_, b"alpha")),
        ("another name", a(r, n, b"a.rs", f_, b"beta")),
        (
            "another language",
            a(Language::Python, n, b"a.rs", f_, b"alpha"),
        ),
        ("the id of a doc", doc_id(b"a.rs")),
        ("empty", String::new()),
        ("not hex", "zz".repeat(32)),
        ("upper case", "A".repeat(64)),
        ("too short", "ab".to_owned()),
    ];
    for (what, id) in wrong {
        let m = retouch(&f.m, "alpha", |n| n.id = id);
        let at = symbol_node(&m, "alpha");
        let got = f.fails(&m, "graph_symbol");
        assert_eq!(got, format!("graph_symbol (node {at}: id)"), "{what}");
    }
}

#[test]
fn an_id_with_another_ordinal_is_left_to_the_recompute_when_the_text_could_hold_it() {
    // The ordinal is not in the node. The check tries every ordinal the text
    // allows (a definition has a name, and names do not overlap, so the ordinal
    // is under the length of the text over the length of the name): 25 bytes and
    // a name of 5 give 0 to 4. The id of ordinal 1 is shaped right, and only the
    // recompute knows that `alpha` is defined once. Ordinal 5 is not possible.
    let f = symbols();
    let at = |m: &Model| m.nodes[symbol_node(m, "alpha")].clone();
    let id_of_ordinal = |o: u32| {
        symbol_id(
            Language::Rust,
            SpanSide::New,
            b"a.rs",
            SymKind::Function,
            b"alpha",
            o,
        )
    };
    let one = retouch(&f.m, "alpha", |n| n.id = id_of_ordinal(1));
    assert_ne!(at(&one).id, at(&f.m).id);
    f.recompute_fails(&one, "nodes");
    let five = retouch(&f.m, "alpha", |n| n.id = id_of_ordinal(5));
    let got = f.fails(&five, "graph_symbol");
    says(
        got,
        "graph_symbol",
        &format!("node {}: id", symbol_node(&five, "alpha")),
    );
}

#[test]
fn an_honest_ordinal_is_found_and_so_is_a_forged_one_past_the_budget_left_alone() {
    // Two functions with one name in one file (two impls): ordinals 0 and 1.
    let mut repo = RepoBuilder::new();
    repo.write(
        "a.rs",
        b"struct A;\nstruct B;\nimpl A {\n    fn new() -> u8 {\n        1\n    }\n}\nimpl B {\n    fn new() -> u8 {\n        1\n    }\n}\n",
    );
    let base = repo.commit("base");
    repo.write(
        "a.rs",
        b"struct A;\nstruct B;\nimpl A {\n    fn new() -> u8 {\n        2\n    }\n}\nimpl B {\n    fn new() -> u8 {\n        2\n    }\n}\n",
    );
    let head = repo.commit("head");
    let f = fx(Scenario { repo, base, head });
    let news: Vec<&Node> = f.m.nodes.iter().filter(|n| n.path == "a.rs").collect();
    assert_eq!(news.len(), 2, "two nodes named new");
    f.passes(&f.m);
    // The budget of hashes spent: the id is left to the recompute, which still
    // refuses a forged one, and the honest model still passes.
    {
        let _caps = Caps::set(0, usize::MAX);
        f.passes(&f.m);
        let m = retouch(&f.m, "new", |n| n.id = "0".repeat(64));
        f.recompute_fails(&m, "nodes");
    }
    // One hash is enough for ordinal 0 and not for ordinal 1: the second node of
    // the name is left alone, and the first is found.
    let _caps = Caps::set(1, usize::MAX);
    f.passes(&f.m);
}

// ---- graph_symbol: name, language, kind, side, range ----

#[test]
fn a_symbol_name_must_be_the_escape_of_the_bytes_of_its_hex() {
    let f = symbols();
    let name_at = |m: &Model| symbol_node(m, "alpha");
    // The hex is not the bytes of the name, is odd, upper case, not hex, empty.
    for (what, hexed, code_text) in [
        ("other bytes", hex(b"zeta"), "name"),
        ("odd length", "616c70686".to_owned(), "name_bytes_hex"),
        ("upper case", "414C504841".to_owned(), "name_bytes_hex"),
        ("not hex", "zz".to_owned(), "name_bytes_hex"),
        ("empty", String::new(), "no name"),
    ] {
        let m = retouch(&f.m, "alpha", |n| fields(n).name_bytes_hex = hexed);
        let got = f.fails(&m, "graph_symbol");
        assert_eq!(
            got,
            format!("graph_symbol (node {}: {code_text})", name_at(&m)),
            "{what}"
        );
    }
    // The text is not the escape of the bytes.
    for text in ["other", "alpha ", ""] {
        let m = retouch(&f.m, "alpha", |n| fields(n).name = text.to_owned());
        let got = f.fails(&m, "graph_symbol");
        assert_eq!(
            got,
            format!("graph_symbol (node {}: name)", symbol_node(&m, text)),
            "{text:?}"
        );
    }
}

#[test]
fn a_hostile_name_is_accepted_only_when_it_is_escaped_exactly() {
    let f = symbols();
    // A control character, a right-to-left override and bytes that are not UTF-8.
    let raw: &[u8] = b"al\x1b\xe2\x80\xaep\xffha";
    let mut m = retouch(&f.m, "alpha", |n| set_name(n, raw));
    let at = m
        .nodes
        .iter()
        .position(|n| {
            n.symbol
                .as_ref()
                .is_some_and(|s| s.name_bytes_hex == hex(raw))
        })
        .expect("the node");
    graph_only(&m).expect("the model alone holds: the escape and the hex agree");
    assert!(!m.nodes[at].symbol.as_ref().unwrap().name.contains('\u{1b}'));
    // The same bytes with the text a lossy decoder gives, or with the raw string.
    for text in [
        String::from_utf8_lossy(raw).into_owned(),
        "al\u{1b}\u{202e}p\u{fffd}ha".to_owned(),
    ] {
        fields(&mut m.nodes[at]).name = text;
        let got = message(graph_only(&m));
        assert_eq!(got, format!("graph_symbol (node {at}: name)"));
    }
}

#[test]
fn a_name_over_256_bytes_is_refused_by_its_hex_before_it_is_decoded() {
    let f = symbols();
    let id = f.m.nodes[symbol_node(&f.m, "alpha")].id.clone();
    let at_cap = vec![b'a'; 256];
    let m = retouch(&f.m, "alpha", |n| set_name(n, &at_cap));
    graph_only(&m).expect("256 bytes is the longest the engine keeps");
    // 514 digits is a name of 257 bytes. 100,000,000 digits is the hex of a name
    // of 50 MB: a check that decoded it would allocate that first.
    for digits in [514usize, 2_000, 100_000_000] {
        let m = retouch(&f.m, "alpha", |n| {
            fields(n).name_bytes_hex = "a".repeat(digits);
        });
        let at = node_by_id(&m, &id);
        let got = f.fails(&m, "graph_symbol");
        assert_eq!(
            got,
            format!("graph_symbol (node {at}: name over 256 bytes)")
        );
    }
}

#[test]
fn a_path_hex_over_the_limit_is_refused_before_it_is_decoded() {
    let f = symbols();
    // 100,000,000 digits is 50 MB of bytes. The limit is twice the longest path
    // a changed file may have (R38). That is looser than any honest node: the
    // longest is a doc, 8 bytes over `MAX_PATH_BYTES` (#123).
    let at_limit = vec![b'p'; 2 * 4096];
    let m = retouch(&f.m, "alpha", |n| set_path(n, &at_limit));
    // Not a changed file, but the bound is not what refuses it.
    assert!(!message(graph_only(&m)).starts_with("graph_doc ("));
    for digits in [2 * (2 * 4096 + 1), 100_000_000] {
        let m = retouch(&f.m, "alpha", |n| n.path_bytes_hex = "a".repeat(digits));
        let at = symbol_node(&m, "alpha");
        let got = f.fails(&m, "graph_doc");
        assert_eq!(got, format!("graph_doc (node {at}: path_bytes_hex)"));
    }
    // A doc node is bound the same way, and a doc of `MAX_PATH_BYTES + 8` bytes
    // (the `AGENTS.md` of the directory of a changed path of `MAX_PATH_BYTES`) is
    // not refused for its length.
    let d = docs();
    let mut m = d.m.clone();
    let doc = node_at(&m, "AGENTS.md");
    let long = vec![b'd'; 4096 + 8];
    let old = m.nodes[doc].id.clone();
    set_path(&mut m.nodes[doc], &long);
    m.nodes[doc].id = doc_id(&long);
    for e in m.edges.iter_mut().filter(|e| e.from == old) {
        e.from = m.nodes[doc].id.clone();
    }
    let m = sorted(m);
    // Whatever else the forged node gets wrong, it is not its length. The engine
    // test `a_doc_path_can_be_8_bytes_longer_than_the_longest_changed_path` has
    // the honest model that passes `check`.
    if let Err(e) = graph_only(&m) {
        assert!(!e.to_string().contains("path_bytes_hex"), "{e}");
    }
    let mut m = d.m.clone();
    let doc = node_at(&m, "AGENTS.md");
    m.nodes[doc].path_bytes_hex = "a".repeat(100_000_000);
    let got = d.fails(&m, "graph_doc");
    assert_eq!(got, format!("graph_doc (node {doc}: path_bytes_hex)"));
}

#[test]
fn a_hostile_symbol_path_is_accepted_only_when_it_is_escaped_exactly() {
    // An affected symbol in an unchanged file, at a path of control characters,
    // a bidi mark and bytes that are not UTF-8.
    let f = uses_fx();
    let raw: &[u8] = b"d\x1b[31m\xe2\x80\xaeo\xff.rs";
    let m = retouch(&f.m, "caller", |n| set_path(n, raw));
    graph_only(&m).expect("the escape matches");
    let at = m
        .nodes
        .iter()
        .position(|n| n.path_bytes_hex == hex(raw))
        .expect("node");
    assert!(
        m.nodes[at]
            .path
            .chars()
            .all(|c| !c.is_control() && c != '\u{202e}')
    );
    for text in [
        String::from_utf8_lossy(raw).into_owned(),
        "d\u{1b}[31m\u{202e}o\u{fffd}.rs".to_owned(),
        String::new(),
    ] {
        let mut m = m.clone();
        m.nodes[at].path = text;
        let got = f.fails(&m, "graph_doc");
        assert_eq!(got, format!("graph_doc (node {at}: path)"));
    }
}

#[test]
fn the_language_and_the_kind_of_a_symbol_must_fit_its_path() {
    let f = symbols();
    // Rust text, so not Python; and a class is Python's.
    let m = retouch(&f.m, "alpha", |n| fields(n).lang = Language::Python);
    let got = f.fails(&m, "graph_symbol");
    says(
        got,
        "graph_symbol",
        &format!("node {}: language", symbol_node(&m, "alpha")),
    );
    let m = retouch(&f.m, "alpha", |n| fields(n).symbol_kind = SymKind::Class);
    let got = f.fails(&m, "graph_symbol");
    says(
        got,
        "graph_symbol",
        &format!("node {}: kind", symbol_node(&m, "alpha")),
    );
    // A Rust kind other than a class is shaped right; its id is the blob stage's.
    let m = retouch(&f.m, "alpha", |n| fields(n).symbol_kind = SymKind::Struct);
    graph_only(&m).expect("a struct is a Rust kind");
    // The language is the one of the path of an affected symbol in an unchanged
    // file: Python has functions and classes, and nothing else.
    let u = uses_fx();
    let py = |kind| {
        retouch(&u.m, "caller", move |n| {
            set_path(n, b"x.py");
            let s = fields(n);
            s.lang = Language::Python;
            s.symbol_kind = kind;
        })
    };
    for kind in [SymKind::Function, SymKind::Class] {
        graph_only(&py(kind)).unwrap_or_else(|e| panic!("{kind:?}: {e}"));
    }
    for kind in [
        SymKind::Struct,
        SymKind::Module,
        SymKind::Macro,
        SymKind::Const,
    ] {
        let m = py(kind);
        let got = message(graph_only(&m));
        assert_eq!(
            got,
            format!("graph_symbol (node {}: kind)", symbol_node(&m, "caller"))
        );
    }
    // And the language of that path is Python, not Rust.
    let m = retouch(&u.m, "caller", |n| set_path(n, b"x.py"));
    let got = message(graph_only(&m));
    assert_eq!(
        got,
        format!(
            "graph_symbol (node {}: language)",
            symbol_node(&m, "caller")
        )
    );
}

#[test]
fn a_removed_symbol_is_on_the_old_side_and_every_other_symbol_on_the_new() {
    let r = rename_fx();
    let bad = [
        (
            "removed on the new side",
            "alpha",
            DocState::Removed,
            SpanSide::New,
        ),
        (
            "modified on the old side",
            "gamma",
            DocState::Modified,
            SpanSide::Old,
        ),
        (
            "added on the old side",
            "gamma",
            DocState::Added,
            SpanSide::Old,
        ),
    ];
    for (what, name, state, side) in bad {
        let m = retouch(&r.m, name, |n| {
            n.state = state;
            fields(n).side = side;
        });
        let got = r.fails(&m, "graph_symbol");
        assert_eq!(
            got,
            format!("graph_symbol (node {}: side)", symbol_node(&m, name)),
            "{what}"
        );
    }
    // The states a node may not have are the existing `graph_doc` check (Task
    // 31): `unchanged` on a changed symbol, a change state on an affected one.
    let m = retouch(&r.m, "gamma", |n| n.state = DocState::Unchanged);
    r.fails(&m, "graph_doc");
    let m = retouch(&r.m, "caller", |n| n.state = DocState::Added);
    r.fails(&m, "graph_doc");
}

#[test]
fn the_line_range_of_a_symbol_must_be_one_line_or_more_and_inside_the_file() {
    let f = symbols();
    // `a.rs` has 3 lines. A length of 0, and a range that wraps, are refused
    // from the model alone.
    let m = retouch(&f.m, "alpha", |n| fields(n).len = 0);
    let got = f.fails(&m, "graph_symbol");
    says(
        got,
        "graph_symbol",
        &format!("node {}: len", symbol_node(&m, "alpha")),
    );
    let m = retouch(&f.m, "alpha", |n| {
        let s = fields(n);
        (s.start, s.len) = (usize::MAX, 2);
    });
    let got = f.fails(&m, "graph_symbol");
    says(
        got,
        "graph_symbol",
        &format!("node {}: range", symbol_node(&m, "alpha")),
    );
    // Past the end of the file: from the blob.
    for (start, len) in [(0, 4), (3, 1), (2, 2), (usize::MAX - 1, 1), (9_999, 1)] {
        let m = retouch(&f.m, "alpha", |n| {
            let s = fields(n);
            (s.start, s.len) = (start, len);
        });
        let got = f.fails(&m, "graph_symbol");
        assert_eq!(
            got,
            format!(
                "graph_symbol (node {}: past the file)",
                symbol_node(&m, "alpha")
            ),
            "{start}+{len}"
        );
    }
    // Inside the file the range is shaped right, and only the recompute knows
    // which lines the definition has.
    for (start, len) in [(0, 1), (2, 1), (1, 2), (0, 3)] {
        let m = retouch(&f.m, "alpha", |n| {
            let s = fields(n);
            (s.start, s.len) = (start, len);
        });
        if (start, len) == (0, 3) {
            f.passes(&m);
        } else {
            f.recompute_fails(&m, "nodes");
        }
    }
}

#[test]
fn a_removed_symbol_range_is_read_against_the_old_text_and_the_others_against_the_new() {
    let r = rename_fx();
    // Old text 7 lines, new text 5. The removed `alpha` may reach line 6 of the
    // old text, which the new text does not have.
    let set = |name: &str, start: usize, len: usize| {
        retouch(&r.m, name, |n| {
            let s = fields(n);
            (s.start, s.len) = (start, len);
        })
    };
    r.recompute_fails(&set("alpha", 6, 1), "nodes");
    let got = r.fails(&set("alpha", 7, 1), "graph_symbol");
    assert!(got.ends_with("past the file)"), "{got}");
    // The added `gamma` is in the new text of 5 lines, and the affected `caller`.
    r.recompute_fails(&set("gamma", 4, 1), "nodes");
    for name in ["gamma", "caller"] {
        let got = r.fails(&set(name, 5, 1), "graph_symbol");
        assert!(got.ends_with("past the file)"), "{name}: {got}");
    }
}

// ---- graph_symbol: counts, paths and edges ----

#[test]
fn more_than_20000_symbol_nodes_of_one_kind_are_refused_by_count() {
    // The model has no JSON reader, so the nodes are built as values: 20,001 of a
    // kind. No loop reads one of them before the count: the first message is the
    // count, and not the order, the field or the edges that these nodes lack.
    let f = symbols();
    let build = |n: usize, kind: NodeKind, state: DocState| {
        let mut m = f.m.clone();
        m.nodes = (0..n).map(|i| forged_symbol(i, kind, state)).collect();
        m
    };
    for (kind, state, what) in [
        (
            NodeKind::ChangedSymbol,
            DocState::Modified,
            "changed_symbol",
        ),
        (
            NodeKind::AffectedSymbol,
            DocState::Unchanged,
            "affected_symbol",
        ),
    ] {
        let m = build(MAX_SYMBOL_NODES + 1, kind, state);
        let got = f.fails(&m, "graph_symbol");
        assert_eq!(
            got,
            format!(
                "graph_symbol ({} {what} nodes, at most {MAX_SYMBOL_NODES})",
                MAX_SYMBOL_NODES + 1
            )
        );
        // At the cap the count is fine: the failure is that no edge uses them.
        let m = build(MAX_SYMBOL_NODES, kind, state);
        let got = f.fails(&m, "graph_doc");
        assert!(got.starts_with("graph_doc ("), "{got}");
    }
}

#[test]
fn a_changed_symbol_must_lie_in_a_changed_file_on_its_side() {
    let f = symbols();
    // A path that no file has, a file of the other side, no path at all.
    for (what, path) in [
        ("no such file", &b"zz.rs"[..]),
        ("a path of no file, deeper", b"src/zz.rs"),
    ] {
        let m = retouch(&f.m, "alpha", |n| set_path(n, path));
        let got = f.fails(&m, "graph_symbol");
        assert_eq!(
            got,
            format!(
                "graph_symbol (node {}: not a changed file)",
                symbol_node(&m, "alpha")
            ),
            "{what}"
        );
    }
    // A removed symbol is at the old path of a file: `a.rs` is both here.
    let r = rename_fx();
    let m = retouch(&r.m, "alpha", |n| set_path(n, b"zz.rs"));
    let got = r.fails(&m, "graph_symbol");
    assert!(got.ends_with("not a changed file)"), "{got}");
}

#[test]
fn an_affected_symbol_node_needs_an_edge_and_a_forged_one_fails_the_recompute() {
    let f = uses_fx();
    // Without an edge of its own the affected node is used by nothing: the `uses`
    // edge is replaced by a `defines` edge to `alpha`, so the nodes are not more
    // than the edges.
    let mut m = f.m.clone();
    let at = kind_at(&m, EdgeKind::Uses);
    m.edges.remove(at);
    let alpha = id_of(&m, "alpha");
    let mut extra = m
        .edges
        .iter()
        .find(|e| e.kind == EdgeKind::Defines && e.to != alpha)
        .expect("the defines edge of beta")
        .clone();
    extra.to = alpha;
    m.edges.push(extra);
    let m = sorted(m);
    let got = f.fails(&m, "graph_doc");
    assert!(got.ends_with("no edge)"), "{got}");
    assert!(
        got.contains(&format!("node {}", symbol_node(&m, "caller"))),
        "{got}"
    );
    // A forged affected node in an unchanged file, with a `uses` edge to `alpha`:
    // shaped right, so the checks that read the model alone pass; the recompute
    // knows that the engine made no such node.
    let mut m = f.m.clone();
    let mut node = forged_symbol(7, NodeKind::AffectedSymbol, DocState::Unchanged);
    set_path(&mut node, b"other.rs");
    let id = node.id.clone();
    m.nodes.push(node);
    m.edges.push(uses_between(
        &id,
        &id_of(&f.m, "alpha"),
        Provenance::Inferred,
        0,
    ));
    f.recompute_fails(&sorted(m), "nodes");
}

// ---- graph_uses_text ----

/// `caller` uses `alpha` on the line `start` of `a.rs`, once.
fn use_at(f: &Fx, start: usize) -> Model {
    let mut m = f.m.clone();
    let at = kind_at(&m, EdgeKind::Uses);
    m.edges[at].evidence = vec![Span {
        file: 0,
        side: SpanSide::New,
        start,
        len: 1,
    }];
    m
}

#[test]
fn the_line_of_a_use_must_hold_the_name_of_the_target() {
    let f = uses_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    // `a.rs` is `fn alpha() -> u8 {`, `    2`, `}`, ``, `fn caller() {`,
    // `    alpha();`, `}`. Line 5 is the use.
    f.passes(&use_at(&f, 5));
    for line in [1, 2, 3, 4, 6] {
        let got = f.fails(&use_at(&f, line), "graph_uses_text");
        assert_eq!(
            got,
            format!("graph_uses_text (edge {at}, span 0: no name on the line)"),
            "line {line}"
        );
    }
    // A line of another file, whose text has no `alpha`.
    let mut m = use_at(&f, 0);
    m.edges[at].evidence[0].file = 1;
    let got = f.fails(&m, "graph_uses_text");
    assert!(got.ends_with("no name on the line)"), "{got}");
}

#[test]
fn a_use_on_a_line_past_the_file_is_graph_uses_text() {
    let f = uses_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    // `a.rs` has 7 lines, 0 to 6.
    for line in [7, 8, 9_999, usize::MAX] {
        let got = f.fails(&use_at(&f, line), "graph_uses_text");
        assert_eq!(
            got,
            format!("graph_uses_text (edge {at}, span 0: line past the file)"),
            "line {line}"
        );
    }
}

#[test]
fn a_use_on_the_old_side_is_refused_before_any_blob_is_read() {
    let f = uses_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    let mut m = use_at(&f, 5);
    m.edges[at].evidence[0].side = SpanSide::Old;
    let got = f.fails(&m, "graph_span");
    assert_eq!(got, format!("graph_span (edge {at}, span 0: use site)"));
}

#[test]
fn the_bytes_on_the_line_are_proved_and_not_the_meaning() {
    // The line that defines `alpha` holds the bytes, so the check accepts it. A
    // definition is not a use, and only the recompute can tell: the check proves
    // that the name occurs on the line, and so would a comment or a longer name.
    let f = uses_fx();
    let m = use_at(&f, 0);
    f.recompute_fails(&m, "edges");
}

#[test]
fn a_use_of_a_removed_symbol_holds_its_old_name_on_the_new_side() {
    let r = rename_fx();
    let at = kind_at(&r.m, EdgeKind::Uses);
    let line = |n: usize| {
        let mut m = r.m.clone();
        m.edges[at].evidence[0].start = n;
        m
    };
    // New line 3 is `    alpha();`: the use of the old name, in new text.
    r.passes(&line(3));
    // Line 0 holds `gamma` and not `alpha`: the target's own name is looked up,
    // the old one, on the side of the use, which is new.
    for n in [0, 1, 2, 4] {
        let got = r.fails(&line(n), "graph_uses_text");
        assert_eq!(
            got,
            format!("graph_uses_text (edge {at}, span 0: no name on the line)"),
            "line {n}"
        );
    }
    // The old text has 7 lines and the new 5: line 5 is past the new text.
    let got = r.fails(&line(5), "graph_uses_text");
    assert!(got.ends_with("line past the file)"), "{got}");
}

#[test]
fn thirty_two_spans_on_one_line_are_32_scans_charged_to_the_budget() {
    let f = uses_fx();
    let at = kind_at(&f.m, EdgeKind::Uses);
    let mut m = use_at(&f, 5);
    m.edges[at].evidence = vec![m.edges[at].evidence[0]; 32];
    m.edges[at].evidence_total = 32;
    // The name ends at byte 9 of `    alpha();`: 9 bytes read for each span.
    let opts = Options::default();
    {
        let _caps = Caps::set(usize::MAX, 32 * 9);
        f.independent(&m, &opts).expect("exactly the budget");
    }
    let _caps = Caps::set(usize::MAX, 32 * 9 - 1);
    let got = f.fails(&m, "graph_uses_text");
    assert_eq!(
        got,
        format!("graph_uses_text (edge {at}, span 31: scan budget)")
    );
}

#[test]
fn spans_on_a_line_a_megabyte_long_are_charged_by_the_bytes_read_and_the_budget_ends_the_flood() {
    // A name at the end of a line of 900,000 bytes costs the line each time it is
    // looked up. 32 spans on that line for each of many edges is the flood that
    // the budget ends. The search is one pass over the line for each span.
    let line = format!(
        "fn caller() {{ let _x = \"{}\"; alpha(); }}",
        "a".repeat(900_000)
    );
    let text = |n: u8| format!("fn alpha() -> u8 {{\n    {n}\n}}\n\n{line}\n");
    let mut repo = RepoBuilder::new();
    repo.write("a.rs", text(1).as_bytes());
    let base = repo.commit("base");
    repo.write("a.rs", text(2).as_bytes());
    let head = repo.commit("head");
    let f = fx(Scenario { repo, base, head });
    f.passes(&f.m);
    let at = kind_at(&f.m, EdgeKind::Uses);
    let honest = f.m.edges[at].evidence[0];
    assert_eq!(honest.start, 4, "the long line is line 4");
    let cost = line.find("alpha").expect("alpha") + "alpha".len();
    let mut m = f.m.clone();
    m.edges[at].evidence = vec![honest; 32];
    m.edges[at].evidence_total = 32;
    // 32 spans of 900 KB: 29 MB, far under the default budget.
    f.independent(&m, &Options::default())
        .expect("under budget");
    // A budget of ten lines and a half ends it at the eleventh span.
    let _caps = Caps::set(usize::MAX, 10 * cost + cost / 2);
    let got = f.fails(&m, "graph_uses_text");
    assert_eq!(
        got,
        format!("graph_uses_text (edge {at}, span 10: scan budget)")
    );
}

#[test]
fn a_blob_that_is_not_read_has_its_text_check_skipped_and_does_not_fail() {
    let f = uses_fx();
    let repo = Repo::open(f.s.repo.path()).unwrap();
    let (tiny, big) = (
        Options {
            max_blob_bytes: 1,
            ..Options::default()
        },
        Options::default(),
    );
    let m = use_at(&f, 1);
    graph_checks::check_graph_bytes(&repo, &f.m, &tiny).expect("honest");
    graph_checks::check_graph_bytes(&repo, &m, &tiny).expect("skipped, not failed");
    assert!(graph_checks::check_graph_bytes(&repo, &m, &big).is_err());
}

#[test]
fn a_text_check_reads_each_side_of_a_file_once_for_moves_symbols_and_uses() {
    // `symbols` and `uses` share a file, and a file side is read once.
    let f = uses_fx();
    BLOB_READS.with(|c| c.set(0));
    let repo = Repo::open(f.s.repo.path()).unwrap();
    graph_checks::check_graph_bytes(&repo, &f.m, &Options::default()).expect("honest");
    let reads = BLOB_READS.with(|c| c.get());
    // Two files, both with a symbol node, and `a.rs` also holds the use: one read
    // of the new side of each, and none for the old sides.
    assert_eq!(reads, 2, "{reads} blob reads");
}

// ---- the search for a name on a line ----

#[test]
fn find_end_is_the_offset_past_the_first_occurrence_and_agrees_with_a_naive_search() {
    let naive = |hay: &[u8], needle: &[u8]| {
        hay.windows(needle.len())
            .position(|w| w == needle)
            .map(|p| p + needle.len())
    };
    // Every string of a and b up to 11 bytes against every needle up to 6.
    let word = |bits: u32, len: u32| -> Vec<u8> {
        (0..len)
            .map(|i| if bits >> i & 1 == 0 { b'a' } else { b'b' })
            .collect()
    };
    let mut checked = 0usize;
    for hl in 0..=11u32 {
        for hb in 0..(1u32 << hl) {
            let hay = word(hb, hl);
            for nl in 1..=6u32 {
                for nb in 0..(1u32 << nl) {
                    let needle = word(nb, nl);
                    assert_eq!(
                        graph_checks::find_end(&hay, &needle),
                        naive(&hay, &needle),
                        "{:?} in {:?}",
                        String::from_utf8_lossy(&needle),
                        String::from_utf8_lossy(&hay)
                    );
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 100_000, "{checked} pairs");
    // No needle, a needle over 256 bytes, and one of exactly 256.
    assert_eq!(graph_checks::find_end(b"abc", b""), None);
    let long = vec![b'a'; 257];
    assert_eq!(graph_checks::find_end(&long, &long), None);
    assert_eq!(graph_checks::find_end(&long, &long[..256]), Some(256));
    // Bytes that are not text.
    assert_eq!(graph_checks::find_end(b"x\xff\x00y", b"\xff\x00"), Some(3));
}

#[test]
fn find_end_is_linear_on_the_input_that_makes_a_naive_search_quadratic() {
    // 255 `a` and a `b`, in 32 MiB of `a`: a naive search compares 255 bytes at
    // each of 32 million places. The needle is not there.
    let hay = vec![b'a'; 32 * 1024 * 1024];
    let mut needle = vec![b'a'; 255];
    needle.push(b'b');
    let t = std::time::Instant::now();
    assert_eq!(graph_checks::find_end(&hay, &needle), None);
    assert!(
        t.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        t.elapsed()
    );
}

#[test]
fn a_list_of_nodes_longer_than_any_model_can_hold_is_refused_by_its_length_alone() {
    // No model has more nodes than twice the cap of a symbol kind, the test nodes
    // (R82), the clause nodes (M3.1) and the 8 docs of each hunk. The refusal reads the length: no node is
    // counted or decoded first. The model has no JSON reader, so 100,000 nodes are
    // built, not 10 million.
    let f = symbols();
    let most = 2 * MAX_SYMBOL_NODES + MAX_TEST_NODES + MAX_CLAUSE_NODES + f.m.hunks.len() * 8;
    let mut m = f.m.clone();
    m.nodes = (0..100_000)
        .map(|i| forged_symbol(i, NodeKind::ChangedSymbol, DocState::Modified))
        .collect();
    let got = f.fails(&m, "graph_doc");
    assert_eq!(got, format!("graph_doc (100000 nodes, at most {most})"));
    // At the bound the nodes are counted, and a kind has too many.
    m.nodes.truncate(most);
    let got = f.fails(&m, "graph_symbol");
    assert!(got.contains("changed_symbol nodes, at most"), "{got}");
}

#[test]
fn the_id_of_a_symbol_in_an_unchanged_file_is_shaped_as_a_sha256_by_the_model_alone() {
    // No blob is read for it, so the shape is all that the checks of step 4 have:
    // 64 lowercase hex digits. The id of a symbol in a changed file is searched
    // for in the text, and fails there with the same code.
    let f = uses_fx();
    let honest = retouch(&f.m, "caller", |n| set_path(n, b"other.rs"));
    graph_only(&honest).expect("the id of the engine has the shape");
    for bad in [
        "",
        "zz",
        "ab",
        &"A".repeat(64),
        &"a".repeat(65),
        &"g".repeat(64),
    ] {
        let m = retouch(&f.m, "caller", |n| {
            set_path(n, b"other.rs");
            n.id = bad.to_owned();
        });
        let got = message(graph_only(&m));
        assert_eq!(
            got,
            format!("graph_symbol (node {}: id)", symbol_node(&m, "caller")),
            "{bad:?}"
        );
    }
}

#[test]
fn the_language_of_a_removed_symbol_is_the_one_of_the_new_path_of_a_renamed_file() {
    // `x.rs` becomes `x.py` with the text of a Python function changed: the engine
    // parses both sides as Python, the language of the new path (R57), so the
    // removed `alpha` is at the old path `x.rs` and its language is Python.
    let mut repo = RepoBuilder::new();
    let body = "    value = 1\n    other = 2\n    third = 3\n    return value + other + third\n";
    repo.write("x.rs", format!("def alpha():\n{body}").as_bytes());
    let base = repo.commit("base");
    repo.remove("x.rs");
    repo.write("x.py", format!("def beta():\n{body}").as_bytes());
    let head = repo.commit("head");
    let f = fx(Scenario { repo, base, head });
    assert_eq!(f.m.files.len(), 1, "one renamed file: {:?}", f.m.files);
    assert_eq!(f.m.files[0].status, "renamed");
    let at = symbol_node(&f.m, "alpha");
    let n = &f.m.nodes[at];
    let s = n.symbol.as_ref().expect("fields");
    assert_eq!(
        (n.path.as_str(), s.lang, s.side),
        ("x.rs", Language::Python, SpanSide::Old)
    );
    f.passes(&f.m);
    // A language the old path alone would give is refused.
    let m = retouch(&f.m, "alpha", |n| fields(n).lang = Language::Rust);
    let got = f.fails(&m, "graph_symbol");
    assert_eq!(
        got,
        format!("graph_symbol (node {}: language)", symbol_node(&m, "alpha"))
    );
}

// ---- likely_covers (M1.5c Task 37, R82, R86) ----

/// A `test` node for a path, as the engine will make one (R82).
fn forged_test_node(path: &str, kind: TestKind) -> Node {
    let bytes = path.as_bytes();
    Node {
        kind: NodeKind::Test,
        id: test_id(kind, bytes),
        path: escape_text(bytes),
        path_bytes_hex: bytes.iter().map(|b| format!("{b:02x}")).collect(),
        state: DocState::Modified,
        symbol: None,
        clause: None,
    }
}

/// A `likely_covers` edge to a hunk, with the hunk's own span (R82).
fn covers(from: &str, h: &ModelHunk, p: Provenance) -> Edge {
    // `Edge::new` refuses `deterministic`: build with a legal one and set it.
    let mut e = Edge::new(
        EdgeKind::LikelyCovers,
        from.to_owned(),
        h.id.clone(),
        Provenance::Approximate,
        vec![new_span(h)],
        1,
        None,
    )
    .expect("a likely_covers edge builds");
    e.provenance = p;
    e
}

/// `rich()` with one test node and one `likely_covers` edge to a hunk of
/// `part.rs`. The node and the edge sort last (node rank 3, edge rank 6).
fn with_cover(f: &Fx, p: Provenance) -> Model {
    let mut m = f.m.clone();
    let node = forged_test_node("tests/part.rs", TestKind::File);
    let h = hunk_of(&m, "part.rs").clone();
    m.edges.push(covers(&node.id, &h, p));
    m.nodes.push(node);
    m
}

/// The codes the loop over the edges can give. A model that is refused by none
/// of them got past the endpoint, provenance and count checks of its edges.
const EDGE_CODES: [&str; 6] = [
    "graph_endpoint",
    "graph_provenance",
    "graph_edge_count",
    "graph_span",
    "graph_order",
    "graph_self_edge",
];

#[test]
fn a_likely_covers_edge_from_a_test_node_to_a_hunk_passes_the_edge_checks() {
    let f = rich();
    for p in [Provenance::Approximate, Provenance::Inferred] {
        let m = with_cover(&f, p);
        // The checks of the test node itself are Task 40's: here the edge is
        // not refused by any check of the edges.
        if let Err(e) = f.independent(&m, &Options::default()) {
            let got = message(Err(e));
            assert!(
                EDGE_CODES.iter().all(|c| !got.starts_with(c)),
                "{p:?}: {got}"
            );
        }
    }
}

#[test]
fn a_likely_covers_edge_must_run_from_a_test_node_to_a_hunk() {
    let f = rich();
    let honest = with_cover(&f, Provenance::Approximate);
    let at = kind_at(&honest, EdgeKind::LikelyCovers);
    let doc = honest
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Doc)
        .expect("a doc")
        .id
        .clone();
    let symbol = honest
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::ChangedSymbol)
        .expect("a symbol")
        .id
        .clone();
    let other_hunk = honest
        .hunks
        .iter()
        .find(|h| h.id != honest.edges[at].to)
        .expect("another hunk")
        .id
        .clone();
    let from = honest.edges[at].from.clone();
    // From a hunk, from a doc, from a changed symbol, from nothing.
    for new_from in [other_hunk, doc.clone(), symbol.clone(), "00".to_owned()] {
        let mut m = honest.clone();
        m.edges[at].from = new_from;
        f.fails(&sorted(m), "graph_endpoint");
    }
    // To a doc, to a symbol, to another test node, to nothing.
    let other_test = forged_test_node("tests/other.rs", TestKind::File).id;
    for new_to in [doc.clone(), symbol.clone(), other_test, "00".to_owned()] {
        let mut m = honest.clone();
        m.nodes
            .push(forged_test_node("tests/other.rs", TestKind::File));
        m.edges[at].to = new_to;
        let got = f.fails(&sorted(m), "graph_endpoint");
        assert!(got.contains("to"), "{got}");
    }
    // A test node is never an endpoint of another kind.
    for (kind, as_from) in [
        (EdgeKind::MovedFrom, true),
        (EdgeKind::MovedFrom, false),
        (EdgeKind::SameEditAs, true),
        (EdgeKind::DeviatesFrom, false),
        (EdgeKind::Governs, true),
        (EdgeKind::Governs, false),
        (EdgeKind::Defines, false),
        (EdgeKind::Uses, true),
        (EdgeKind::Uses, false),
    ] {
        let mut m = honest.clone();
        let Some(i) = m.edges.iter().position(|e| e.kind == kind) else {
            continue;
        };
        if as_from {
            m.edges[i].from = from.clone();
        } else {
            m.edges[i].to = from.clone();
        }
        f.fails(&sorted(m), "graph_endpoint");
    }
}

#[test]
fn a_likely_covers_edge_is_never_deterministic() {
    let f = rich();
    // `deterministic` is refused by the one table, from a node that exists.
    let m = with_cover(&f, Provenance::Deterministic);
    f.fails(&m, "graph_provenance");
    for p in [Provenance::Approximate, Provenance::Inferred] {
        let m = with_cover(&f, p);
        assert!(provenance_allowed(EdgeKind::LikelyCovers, p));
        if let Err(e) = f.independent(&m, &Options::default()) {
            let got = message(Err(e));
            assert!(!got.starts_with("graph_provenance"), "{p:?}: {got}");
        }
    }
}

#[test]
fn a_hunk_has_at_most_16_likely_covers_edges_counted_before_any_edge_is_read() {
    let f = rich();
    let h = hunk_of(&f.m, "part.rs").clone();
    // `n` edges into one hunk from `n` test ids that are no node, all
    // `deterministic` and out of the allowed order: a check that reads the
    // edges first says another code. The count is read first.
    let many = |n: usize| -> Model {
        let mut m = f.m.clone();
        for i in 0..n {
            m.edges
                .push(covers(&format!("{i:064x}"), &h, Provenance::Deterministic));
        }
        m
    };
    // 17 are one too many.
    let got = f.fails(&many(17), "graph_edge_count");
    assert!(got.contains("17"), "{got}");
    // 16 are not: the count is not the failure.
    let got = message(f.independent(&many(16), &Options::default()));
    assert!(!got.starts_with("graph_edge_count"), "{got}");
    // The count is for each hunk: 16 into one and 16 into another are fine.
    let other =
        f.m.hunks
            .iter()
            .find(|x| x.id != h.id)
            .expect("another hunk")
            .clone();
    let mut m = many(16);
    for i in 0..16 {
        m.edges.push(covers(
            &format!("{i:064x}"),
            &other,
            Provenance::Deterministic,
        ));
    }
    let got = message(f.independent(&m, &Options::default()));
    assert!(!got.starts_with("graph_edge_count"), "{got}");
}

#[test]
fn the_edge_cap_adds_16_likely_covers_edges_for_each_hunk_read_before_any_loop() {
    let f = group();
    let hunks = f.m.hunks.len();
    let symbols = f.m.nodes.iter().filter(|n| n.kind != NodeKind::Doc).count();
    let moves: usize = f.m.hunks.iter().map(|h| h.old_len / 2).sum();
    // Written out here: group and governs edges, moves, `defines`, `uses` and
    // the new term, `min(16 * hunks, 100,000)`.
    let cap = hunks * 9
        + moves.min(50_000)
        + (symbols * hunks).min(100_000)
        + (symbols * 64).min(100_000)
        + (16 * hunks).min(100_000);
    assert_eq!(cap, honest_edge_bound(&f.m));
    // A flood of `likely_covers` edges whose first span is bad too: a check
    // that walks the edges, or counts them for a hunk, says another code. The
    // cap is read first.
    let h = f.m.hunks[0].clone();
    let mut dup = covers(&format!("{:064x}", 1), &h, Provenance::Approximate);
    dup.evidence[0].file = usize::MAX;
    let mut m = f.m.clone();
    m.edges = vec![dup; cap + 1];
    let got = f.fails(&m, "graph_span");
    assert_eq!(
        got,
        format!("graph_span ({} edges, at most {cap})", cap + 1)
    );
    // One past the cap without the new term is no flood: the count passes and
    // the order says what is wrong.
    let old = cap - 16 * hunks;
    let defines = f.m.edges[kind_at(&f.m, EdgeKind::Defines)].clone();
    let mut m = f.m.clone();
    m.edges = vec![defines; old + 1];
    let got = f.fails(&m, "graph_order");
    assert!(got.starts_with("graph_order ("), "{got}");
}

#[test]
fn test_link_edges_is_a_known_incomplete_code_and_an_unknown_one_is_still_refused() {
    let f = rich();
    // Shaped right: only the recompute knows it is the wrong word.
    let mut m = f.m.clone();
    m.graph.incomplete = vec!["test_link_edges".to_owned()];
    f.recompute_fails(&m, "graph");
    // Sorted among the others: `symbols_walk` < `test_link_edges` < `uses_bytes`.
    let mut m = f.m.clone();
    m.graph.incomplete = ["symbols_walk", "test_link_edges", "uses_bytes"]
        .map(str::to_owned)
        .to_vec();
    f.recompute_fails(&m, "graph");
    // Out of order, or a near miss, is still `graph_order`. The old name,
    // `coverage_edges` (R87, renamed in M1.7, R94), is unknown now.
    for list in [
        vec!["uses_bytes", "test_link_edges"],
        vec!["test_link_edge"],
        vec!["test_link_edges", "test_link_edges"],
        vec!["test_tests"],
        vec!["Test_Link_Edges"],
        vec!["coverage_edges"],
    ] {
        let mut m = f.m.clone();
        m.graph.incomplete = list.into_iter().map(str::to_owned).collect();
        let got = f.fails(&m, "graph_order");
        assert!(got.contains("incomplete"), "{got}");
    }
}

// ---- test nodes and test_links (M1.5c Task 40, R82, R83, R86) ----

use crate::model::NotAnalyzed;
use crate::model::graph::TestLinks;

/// The Rust file of `cover()`: two functions and a test module. The three edits
/// of `head` are one in each function and one in the test module, so the file
/// has three hunks and the last lies inside the test range.
const COV_RS_OLD: &str = "pub fn alpha() -> u32 {\n    one()\n}\n\npub fn beta() -> u32 {\n    one()\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {\n        assert_eq!(1, 1);\n    }\n}\n";

/// A Rust file with an in-file test module and a name-matching test file, a
/// Python module with a name match and an import match, a Go file, a changed test
/// file and a deleted one.
///
/// Files, in order: `lib/util.go` (no test_links), `pkg/m.py` (links 2),
/// `src/a.rs` (links 2), `tests/b.rs` and `tests/gone.rs` (a test file: no
/// test_links). Test nodes: the files `tests/a.rs`, `tests/test_m.py` and
/// `tests/test_uses.py`, and the in-file tests of `src/a.rs`. `tests/a.rs` links
/// the three hunks of `src/a.rs` and the in-file node the first two.
fn cover() -> Fx {
    let mut repo = RepoBuilder::new();
    repo.write("src/a.rs", COV_RS_OLD.as_bytes());
    repo.write("tests/a.rs", b"// tests of alpha\n");
    repo.write("tests/b.rs", b"// first\n");
    repo.write("tests/gone.rs", b"// gone\n");
    repo.write("pkg/m.py", b"def f():\n    return 1\n");
    repo.write("tests/test_m.py", b"def test_m():\n    pass\n");
    repo.write(
        "tests/test_uses.py",
        b"import pkg.m\n\n\ndef test_uses():\n    pass\n",
    );
    repo.write(
        "lib/util.go",
        b"package lib\n\nfunc One() int { return 1 }\n",
    );
    let base = repo.commit("base");
    repo.write(
        "src/a.rs",
        COV_RS_OLD
            .replace("one()", "two()")
            .replace("(1, 1)", "(2, 2)")
            .as_bytes(),
    );
    repo.write("tests/b.rs", b"// second\n");
    repo.remove("tests/gone.rs");
    repo.write("pkg/m.py", b"def f():\n    return 2\n");
    repo.write(
        "lib/util.go",
        b"package lib\n\nfunc One() int { return 2 }\n",
    );
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

fn file_at(m: &Model, path: &str) -> usize {
    m.files
        .iter()
        .position(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
        .unwrap_or_else(|| panic!("no file {path}"))
}

fn test_node(m: &Model, path: &str) -> usize {
    m.nodes
        .iter()
        .position(|n| n.kind == NodeKind::Test && n.path == path)
        .unwrap_or_else(|| panic!("no test node {path}"))
}

/// The hunks of a file, in order.
fn hunks_of<'a>(m: &'a Model, path: &str) -> Vec<&'a ModelHunk> {
    let file = file_at(m, path);
    m.hunks.iter().filter(|h| h.file == file).collect()
}

/// The model with the test node at `path` changed, sorted, and the edges that
/// start at it following a new id.
fn retest(m: &Model, path: &str, change: impl FnOnce(&mut Node)) -> Model {
    let mut m = m.clone();
    let at = test_node(&m, path);
    let old = m.nodes[at].id.clone();
    change(&mut m.nodes[at]);
    let new = m.nodes[at].id.clone();
    for e in &mut m.edges {
        if e.from == old {
            e.from = new.clone();
        }
    }
    sorted(m)
}

fn retest_links(m: &Model, path: &str, change: impl FnOnce(&mut TestLinks)) -> Model {
    let mut m = m.clone();
    let at = file_at(&m, path);
    change(m.files[at].test_links.as_mut().expect("a test_links"));
    m
}

fn strs(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn the_cover_fixture_has_the_shapes_the_tests_below_rely_on() {
    let f = cover();
    let m = &f.m;
    let cov = |p: &str| m.files[file_at(m, p)].test_links.clone();
    assert_eq!(cov("lib/util.go"), None);
    assert_eq!(cov("tests/b.rs"), None);
    assert_eq!(cov("tests/gone.rs"), None);
    assert_eq!(
        cov("pkg/m.py"),
        Some(TestLinks {
            checked: strs(&["import", "name"]),
            incomplete: vec![],
            links: 2
        })
    );
    assert_eq!(
        cov("src/a.rs"),
        Some(TestLinks {
            checked: strs(&["in_file", "name"]),
            incomplete: strs(&["import_unsupported"]),
            links: 2
        })
    );
    let tests: Vec<&str> = m
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Test)
        .map(|n| n.path.as_str())
        .collect();
    assert_eq!(tests.len(), 4, "{tests:?}");
    for p in [
        "tests/a.rs",
        "tests/test_m.py",
        "tests/test_uses.py",
        "src/a.rs",
    ] {
        assert!(tests.contains(&p), "{p} in {tests:?}");
    }
    let from = |p: &str| {
        let id = &m.nodes[test_node(m, p)].id;
        m.edges
            .iter()
            .filter(|e| e.kind == EdgeKind::LikelyCovers && &e.from == id)
            .count()
    };
    assert_eq!((from("tests/a.rs"), from("src/a.rs")), (3, 2));
    assert_eq!(hunks_of(m, "src/a.rs").len(), 3);
    f.passes(m);
}

#[test]
fn a_test_node_id_must_be_the_hash_of_its_own_fields_for_one_of_the_two_kinds() {
    let f = cover();
    // Any other id, with the edges following it.
    for bad in ["", "ab", &"0".repeat(64), &"A".repeat(64)] {
        let m = retest(&f.m, "tests/a.rs", |n| n.id = (*bad).to_owned());
        let at = test_node(&m, "tests/a.rs");
        let got = f.fails(&m, "graph_test_node");
        assert_eq!(got, format!("graph_test_node (node {at}: id)"), "{bad:?}");
    }
    // The id of a doc or a symbol of the same path is no test id.
    let m = retest(&f.m, "tests/a.rs", |n| n.id = doc_id(b"tests/a.rs"));
    f.fails(&m, "graph_test_node");
    // The kind is read by hashing both: the id of the other kind, for a path that
    // fits it, is an id. A test file at a path that is not a changed one is fine,
    // and the id of the in-file kind there says that it is in-file.
    let m = retest(&f.m, "tests/a.rs", |n| {
        n.id = test_id(TestKind::InFile, b"tests/a.rs");
    });
    let at = test_node(&m, "tests/a.rs");
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(
        got,
        format!("graph_test_node (node {at}: in-file path is not a changed file)")
    );
    // The in-file node is an in-file one by its id: the id of the file kind at
    // its path is accepted as a file test, which needs no changed path.
    let m = retest(&f.m, "src/a.rs", |n| {
        n.id = test_id(TestKind::File, b"src/a.rs");
    });
    if let Err(e) = f.independent(&m, &Options::default()) {
        let got = message(Err(e));
        assert!(!got.starts_with("graph_test_node ("), "{got}");
    }
}

#[test]
fn a_test_node_path_hex_that_is_odd_or_not_hex_is_graph_test_node() {
    let f = cover();
    for bad in ["abc", "zz", "a", " 0", "é1"] {
        let m = retest(&f.m, "tests/a.rs", |n| n.path_bytes_hex = bad.to_owned());
        let at = test_node(&m, "tests/a.rs");
        let got = f.fails(&m, "graph_test_node");
        assert_eq!(
            got,
            format!("graph_test_node (node {at}: path_bytes_hex)"),
            "{bad:?}"
        );
    }
    // An empty path is no path.
    let m = retest(&f.m, "tests/a.rs", |n| n.path_bytes_hex = String::new());
    let at = test_node(&m, "tests/a.rs");
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(got, format!("graph_test_node (node {at}: path_bytes_hex)"));
}

#[test]
fn a_test_node_path_hex_of_10_mb_is_refused_before_it_is_decoded() {
    let f = cover();
    // 10,000,000 digits is 5 MB of bytes, well past twice the longest path of a
    // changed file. They are valid hex: a check that decoded them would go on to
    // say that the path text is not their escape, which is another message.
    for digits in [2 * (2 * 4096 + 1), 10_000_000] {
        let m = retest(&f.m, "tests/a.rs", |n| {
            n.path_bytes_hex = "a".repeat(digits);
        });
        let at = test_node(&m, "tests/a.rs");
        let got = f.fails(&m, "graph_test_node");
        assert_eq!(got, format!("graph_test_node (node {at}: path_bytes_hex)"));
    }
    // At the limit (a path of `MAX_PATH_BYTES`) the hex is decoded, and the text
    // is what is wrong.
    let m = retest(&f.m, "tests/a.rs", |n| {
        n.path_bytes_hex = "a".repeat(2 * 4096);
    });
    let at = test_node(&m, "tests/a.rs");
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(got, format!("graph_test_node (node {at}: path)"));
}

/// A test node path is at most `MAX_PATH_BYTES` (ADR 0026): a changed path may
/// not be longer (R38), and the stage never makes a test node from a longer
/// one. An honest node of 4,096 bytes passes, and one of 4,097 does not, though
/// its id, its text and its hex all agree.
#[test]
fn a_test_node_path_over_the_path_limit_is_graph_test_node() {
    let f = cover();
    let node_of = |len: usize| {
        let path = vec![b'x'; len];
        retest(&f.m, "tests/a.rs", |n| {
            n.id = test_id(TestKind::File, &path);
            set_path(n, &path);
        })
    };
    graph_only(&node_of(4096)).expect("a path at the limit");
    let m = node_of(4097);
    let at = m
        .nodes
        .iter()
        .position(|n| n.kind == NodeKind::Test && n.path.len() == 4097)
        .expect("the node");
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(got, format!("graph_test_node (node {at}: path_bytes_hex)"));
}

#[test]
fn a_test_node_path_must_be_the_escape_of_its_bytes() {
    let f = cover();
    for bad in ["tests/A.rs", "", "tests/a.rs ", "tests\\a.rs"] {
        let m = retest(&f.m, "tests/a.rs", |n| n.path = bad.to_owned());
        let at = node_by_id(&m, &test_id(TestKind::File, b"tests/a.rs"));
        let got = f.fails(&m, "graph_test_node");
        assert_eq!(got, format!("graph_test_node (node {at}: path)"), "{bad:?}");
    }
    // A hostile name is accepted only when it is escaped exactly.
    let raw = b"tests/\x1b[2Jx\xe2\x80\xaey\xff.rs";
    let honest = retest(&f.m, "tests/a.rs", |n| {
        n.id = test_id(TestKind::File, raw);
        set_path(n, raw);
    });
    graph_only(&honest).expect("an exact escape");
    let m = retest(&f.m, "tests/a.rs", |n| {
        n.id = test_id(TestKind::File, raw);
        n.path = String::from_utf8_lossy(raw).into_owned();
        n.path_bytes_hex = hex(raw);
    });
    let at = test_node(&m, &String::from_utf8_lossy(raw));
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(got, format!("graph_test_node (node {at}: path)"));
}

#[test]
fn a_test_node_state_is_unchanged_modified_or_added_and_it_has_no_symbol_fields() {
    let f = cover();
    for state in [DocState::Unchanged, DocState::Modified, DocState::Added] {
        let m = retest(&f.m, "tests/a.rs", |n| n.state = state);
        graph_only(&m).expect("a state of the set");
    }
    for state in [DocState::Deleted, DocState::Removed] {
        let m = retest(&f.m, "tests/a.rs", |n| n.state = state);
        let at = test_node(&m, "tests/a.rs");
        let got = f.fails(&m, "graph_test_node");
        assert_eq!(got, format!("graph_test_node (node {at}: state)"));
    }
    let m = retest(&f.m, "tests/a.rs", |n| {
        n.symbol = forged_symbol(0, NodeKind::ChangedSymbol, DocState::Added).symbol;
    });
    let at = test_node(&m, "tests/a.rs");
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(got, format!("graph_test_node (node {at}: symbol fields)"));
}

#[test]
fn a_test_node_that_no_edge_uses_is_graph_test_node() {
    let f = cover();
    let mut m = f.m.clone();
    m.nodes
        .push(forged_test_node("tests/zz.rs", TestKind::File));
    let m = sorted(m);
    let at = test_node(&m, "tests/zz.rs");
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(got, format!("graph_test_node (node {at}: no edge)"));
    // Its edges removed, an honest node is the same.
    let mut m = f.m.clone();
    let id = m.nodes[test_node(&m, "tests/test_m.py")].id.clone();
    m.edges.retain(|e| e.from != id);
    let at = test_node(&m, "tests/test_m.py");
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(got, format!("graph_test_node (node {at}: no edge)"));
}

#[test]
fn an_in_file_test_node_must_name_a_changed_file() {
    let f = cover();
    // The in-file node at a path no changed file has.
    for path in ["src/other.rs", "tests/a.rs", "pkg"] {
        let m = retest(&f.m, "src/a.rs", |n| {
            n.id = test_id(TestKind::InFile, path.as_bytes());
            set_path(n, path.as_bytes());
        });
        let at = test_node(&m, path);
        let got = f.fails(&m, "graph_test_node");
        assert_eq!(
            got,
            format!("graph_test_node (node {at}: in-file path is not a changed file)"),
            "{path}"
        );
    }
    // The old path of a renamed file is not at the head, and the path of a
    // deleted file is not either: both are the same refusal.
    let m = retest(&f.m, "src/a.rs", |n| {
        n.id = test_id(TestKind::InFile, b"tests/gone.rs");
        set_path(n, b"tests/gone.rs");
    });
    f.fails(&m, "graph_test_node");
    // A changed file is fine, whatever its kind: `lib/util.go` is one.
    let m = retest(&f.m, "src/a.rs", |n| {
        n.id = test_id(TestKind::InFile, b"lib/util.go");
        set_path(n, b"lib/util.go");
    });
    if let Err(e) = f.independent(&m, &Options::default()) {
        let got = message(Err(e));
        assert!(!got.starts_with("graph_test_node ("), "{got}");
    }
}

#[test]
fn a_file_test_node_must_not_be_a_deleted_file() {
    let f = cover();
    let m = retest(&f.m, "tests/a.rs", |n| {
        n.id = test_id(TestKind::File, b"tests/gone.rs");
        set_path(n, b"tests/gone.rs");
    });
    let at = test_node(&m, "tests/gone.rs");
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(
        got,
        format!("graph_test_node (node {at}: path is a deleted file)")
    );
    // A path that no file has is no deleted file: only the recompute says that no
    // such test exists.
    let m = retest(&f.m, "tests/a.rs", |n| {
        n.id = test_id(TestKind::File, b"tests/never.rs");
        set_path(n, b"tests/never.rs");
    });
    graph_only(&m).expect("not a deleted path");
    // A changed file that is not deleted is a test file like any other.
    let m = retest(&f.m, "tests/a.rs", |n| {
        n.id = test_id(TestKind::File, b"tests/b.rs");
        set_path(n, b"tests/b.rs");
    });
    graph_only(&m).expect("a modified test file");
}

#[test]
fn more_than_20000_test_nodes_are_refused_by_count_before_any_node_is_read() {
    // No model has more nodes than twice the cap of a symbol kind, the test nodes,
    // the clause nodes and the 8 docs of each hunk: the length alone refuses 100,000 (10 million
    // would be the same read of one number; the model has no JSON reader, so
    // values are built, not text). At that bound the nodes are counted, and the
    // test nodes are too many: a check that went on to read a node would say
    // another code, as every id here is wrong.
    let f = cover();
    let most = 2 * MAX_SYMBOL_NODES + MAX_TEST_NODES + MAX_CLAUSE_NODES + f.m.hunks.len() * 8;
    let one = forged_test_node("t/x.rs", TestKind::File);
    let mut m = f.m.clone();
    m.nodes = (0..100_000).map(|_| one.clone()).collect();
    let got = f.fails(&m, "graph_doc");
    assert_eq!(got, format!("graph_doc (100000 nodes, at most {most})"));
    m.nodes.truncate(most);
    let got = f.fails(&m, "graph_test_node");
    assert_eq!(
        got,
        format!("graph_test_node ({most} test nodes, at most {MAX_TEST_NODES})")
    );
    // 20,000 are not too many: the count is not what refuses them.
    m.nodes.truncate(MAX_TEST_NODES);
    let got = message(f.independent(&m, &Options::default()));
    assert!(!got.contains("test nodes, at most"), "{got}");
}

// ---- graph_test_links ----

#[test]
fn an_honest_test_links_passes_and_so_do_the_sets_of_the_other_tiers() {
    let f = cover();
    f.passes(&f.m);
    // Every sorted subset of the closed sets is the right shape for the sets
    // themselves: what a Rust or Python file must hold is the next test.
    let m = retest_links(&f.m, "src/a.rs", |c| {
        c.incomplete = strs(&["bad_object", "import_unsupported", "tests_truncated"]);
    });
    graph_checks::check_test_links(&m).expect("sorted and known");
}

#[test]
fn test_links_links_must_be_the_number_of_distinct_test_nodes_that_link_the_file() {
    let f = cover();
    // The honest 2 is two nodes of five edges (3 and 2): a count of edges is 5.
    for bad in [0, 1, 3, 5, 16] {
        let m = retest_links(&f.m, "src/a.rs", |c| c.links = bad);
        let at = file_at(&m, "src/a.rs");
        let got = f.fails(&m, "graph_test_links");
        assert_eq!(
            got,
            format!("graph_test_links (file {at}: links {bad}, test nodes that link it 2)"),
            "{bad}"
        );
    }
    // More than 16 is refused by its own bound.
    for bad in [17, usize::MAX] {
        let m = retest_links(&f.m, "pkg/m.py", |c| c.links = bad);
        let at = file_at(&m, "pkg/m.py");
        let got = f.fails(&m, "graph_test_links");
        assert_eq!(
            got,
            format!("graph_test_links (file {at}: links {bad}, at most 16)")
        );
    }
}

#[test]
fn a_file_with_no_test_links_has_no_likely_covers_edge_into_its_hunks() {
    let f = cover();
    for path in ["src/a.rs", "pkg/m.py"] {
        let mut m = f.m.clone();
        let at = file_at(&m, path);
        m.files[at].test_links = None;
        let got = f.fails(&m, "graph_test_links");
        assert_eq!(
            got,
            format!("graph_test_links (file {at}: no test_links, and a test node links it)"),
            "{path}"
        );
    }
}

#[test]
fn test_links_checked_and_incomplete_are_in_their_sets_sorted_without_repeats() {
    let f = cover();
    let at = file_at(&f.m, "src/a.rs");
    for list in [
        vec!["name", "in_file"],
        vec!["in_file", "in_file", "name"],
        vec!["in_file", "name", "zz"],
        vec!["In_File", "name"],
        vec!["in_file"],
        vec!["import", "in_file", "name"],
        vec![],
    ] {
        let m = retest_links(&f.m, "src/a.rs", |c| c.checked = strs(&list));
        let got = f.fails(&m, "graph_test_links");
        assert!(
            got.starts_with(&format!("graph_test_links (file {at}: checked")),
            "{list:?}: {got}"
        );
    }
    for list in [
        vec!["import_unsupported", "bad_object"],
        vec!["import_unsupported", "import_unsupported"],
        vec!["import_unsupported", "unknown_reason"],
        vec!["Import_Unsupported"],
        vec!["bad_object", "bad_object", "import_unsupported"],
    ] {
        let m = retest_links(&f.m, "src/a.rs", |c| c.incomplete = strs(&list));
        let got = f.fails(&m, "graph_test_links");
        assert!(
            got.starts_with(&format!("graph_test_links (file {at}: incomplete")),
            "{list:?}: {got}"
        );
    }
}

#[test]
fn a_flood_in_checked_or_incomplete_is_refused_by_its_length() {
    let f = cover();
    let at = file_at(&f.m, "src/a.rs");
    // A million entries, none of them in the set: a check that read the first
    // would name it. The length is read first.
    let flood = vec!["zz".to_owned(); 1_000_000];
    let m = retest_links(&f.m, "src/a.rs", |c| c.checked.clone_from(&flood));
    let got = f.fails(&m, "graph_test_links");
    assert_eq!(
        got,
        format!("graph_test_links (file {at}: checked, 1000000 entries, at most 3)")
    );
    let m = retest_links(&f.m, "src/a.rs", |c| c.incomplete.clone_from(&flood));
    let got = f.fails(&m, "graph_test_links");
    assert_eq!(
        got,
        format!("graph_test_links (file {at}: incomplete, 1000000 entries, at most 8)")
    );
}

#[test]
fn test_links_on_a_file_that_is_not_rust_or_python_is_graph_test_links() {
    let f = cover();
    // A Go file, and a file that has no new path.
    for (path, what) in [
        ("lib/util.go", "not a Rust or Python path"),
        ("tests/gone.rs", "no new path"),
    ] {
        let mut m = f.m.clone();
        let at = file_at(&m, path);
        m.files[at].test_links = Some(TestLinks {
            checked: strs(&["in_file", "name"]),
            incomplete: strs(&["import_unsupported"]),
            links: 0,
        });
        let got = f.fails(&m, "graph_test_links");
        assert_eq!(
            got,
            format!("graph_test_links (file {at}: {what})"),
            "{path}"
        );
    }
}

#[test]
fn test_links_on_a_file_whose_content_kind_is_not_code_is_graph_test_links() {
    let f = cover();
    // `tests/b.rs` is Rust by its path, and a test file by its kind.
    let mut m = f.m.clone();
    let at = file_at(&m, "tests/b.rs");
    m.files[at].test_links = Some(TestLinks {
        checked: strs(&["in_file", "name"]),
        incomplete: strs(&["import_unsupported"]),
        links: 0,
    });
    let got = f.fails(&m, "graph_test_links");
    assert_eq!(
        got,
        format!("graph_test_links (file {at}: content kind is not code)")
    );
}

#[test]
fn a_file_with_a_reason_in_not_analyzed_has_no_test_links() {
    let f = cover();
    let mut m = f.m.clone();
    let at = file_at(&m, "pkg/m.py");
    m.not_analyzed.push(NotAnalyzed {
        file: at,
        path: "pkg/m.py".to_owned(),
        path_bytes_hex: hex(b"pkg/m.py"),
        reason: Reason::NonUtf8,
    });
    let got = f.fails(&m, "graph_test_links");
    assert_eq!(
        got,
        format!("graph_test_links (file {at}: not analyzed, and it has test_links)")
    );
}

#[test]
fn a_rust_file_says_import_unsupported_and_a_python_file_does_not() {
    let f = cover();
    let rs = file_at(&f.m, "src/a.rs");
    let py = file_at(&f.m, "pkg/m.py");
    let m = retest_links(&f.m, "src/a.rs", |c| c.incomplete = vec![]);
    let got = f.fails(&m, "graph_test_links");
    assert_eq!(
        got,
        format!("graph_test_links (file {rs}: a Rust file says import_unsupported)")
    );
    let m = retest_links(&f.m, "pkg/m.py", |c| {
        c.incomplete = strs(&["import_unsupported"]);
    });
    let got = f.fails(&m, "graph_test_links");
    assert_eq!(
        got,
        format!("graph_test_links (file {py}: a Python file does not say import_unsupported)")
    );
}

#[test]
fn checked_is_the_two_tiers_of_the_language_of_the_file() {
    let f = cover();
    let rs = file_at(&f.m, "src/a.rs");
    let py = file_at(&f.m, "pkg/m.py");
    // The Python tiers on a Rust file, the Rust tiers on a Python file, and the
    // one tier that Python had before the import tier.
    for (path, at, list) in [
        ("src/a.rs", rs, vec!["import", "name"]),
        ("src/a.rs", rs, vec!["name"]),
        ("pkg/m.py", py, vec!["in_file", "name"]),
        ("pkg/m.py", py, vec!["name"]),
    ] {
        let m = retest_links(&f.m, path, |c| c.checked = strs(&list));
        let got = f.fails(&m, "graph_test_links");
        assert_eq!(
            got,
            format!("graph_test_links (file {at}: checked is not the tiers of its language)"),
            "{path} {list:?}"
        );
    }
}

// ---- a likely_covers edge has one span ----

#[test]
fn a_likely_covers_edge_has_exactly_one_span_and_a_total_of_one() {
    let f = cover();
    let at = kind_at(&f.m, EdgeKind::LikelyCovers);
    let span = f.m.edges[at].evidence[0];
    for (spans, total) in [(2, 2), (2, 1), (1, 2), (1, 0), (3, 3)] {
        let mut m = f.m.clone();
        m.edges[at].evidence = vec![span; spans];
        m.edges[at].evidence_total = total;
        let got = f.fails(&m, "graph_span");
        assert_eq!(
            got,
            format!(
                "graph_span (edge {at}: likely_covers has {spans} spans, total {total}, wants one of one)"
            ),
            "{spans} {total}"
        );
    }
    let mut m = f.m.clone();
    m.edges[at].evidence.clear();
    f.fails(&m, "graph_span");
}

// ---- what the independent checks leave to the recompute ----

#[test]
fn a_removed_link_fails_the_recompute() {
    let f = cover();
    // The in-file node keeps its other edge, so it is in use and `links` is the
    // same: the model is well formed and it is not the engine's.
    let infile = f.m.nodes[test_node(&f.m, "src/a.rs")].id.clone();
    let second = hunks_of(&f.m, "src/a.rs")[1].id.clone();
    let mut m = f.m.clone();
    let before = m.edges.len();
    m.edges.retain(|e| !(e.from == infile && e.to == second));
    assert_eq!(m.edges.len(), before - 1);
    f.recompute_fails(&m, "edges");
}

#[test]
fn an_added_link_fails_the_recompute() {
    let f = cover();
    // The in-file node links the hunks outside the test module: an edge to the
    // hunk inside it is well formed, `links` is the same and it is not the
    // engine's.
    let infile = f.m.nodes[test_node(&f.m, "src/a.rs")].id.clone();
    let inside = hunks_of(&f.m, "src/a.rs")[2].clone();
    let mut m = f.m.clone();
    m.edges
        .push(covers(&infile, &inside, Provenance::Approximate));
    let m = sorted(m);
    f.recompute_fails(&m, "edges");
}

#[test]
fn a_changed_test_links_fails_the_recompute() {
    let f = cover();
    // A reason that fits the set and the order, that the engine did not give.
    let m = retest_links(&f.m, "src/a.rs", |c| {
        c.incomplete = strs(&["bad_object", "import_unsupported"]);
    });
    f.recompute_fails(&m, "files");
    // The same for the other language.
    let m = retest_links(&f.m, "pkg/m.py", |c| c.incomplete = strs(&["read_files"]));
    f.recompute_fails(&m, "files");
}

// ---- graph_cohort (M1.6 Task 43, R92) ----
//
// The model is the one of the `cohorts` scenario (eight cohorts): `src/ledger.rs`
// has two hunks of one changed symbol, `src/sites/s0.rs` to `s3.rs` are one edit
// group, `src/ping.rs` and `src/pong.rs` are one cohort by a cycle of `uses`
// (no edge joins them), and `money`, `stamp`, `probe`, `unit` and `notes/plan.txt`
// are alone. Each forged model keeps every other rule true, so the check named
// is the only one that can refuse it, and each message is compared whole.

use crate::model::{Cohort, cohort_id};

fn cohort_fx() -> Fx {
    fx(review_testkit::cohorts())
}

fn made(members: &[&str]) -> Cohort {
    Cohort {
        id: cohort_id(members),
        hunks: members.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn recohort(m: &Model, change: impl FnOnce(&mut Vec<Cohort>)) -> Model {
    let mut m = m.clone();
    change(&mut m.cohorts);
    m
}

/// The position of the cohort that holds `hunk`.
fn cohort_with(m: &Model, hunk: &str) -> usize {
    m.cohorts
        .iter()
        .position(|c| c.hunks.iter().any(|h| h == hunk))
        .unwrap_or_else(|| panic!("no cohort holds {hunk}"))
}

fn hunk_id(m: &Model, path: &str) -> String {
    hunk_of(m, path).id.clone()
}

/// The model with the cohort at `at` replaced by one cohort for each list.
fn split(m: &Model, at: usize, parts: &[&[&str]]) -> Model {
    recohort(m, |c| {
        c.splice(at..=at, parts.iter().map(|p| made(p)));
    })
}

fn cohort_says(f: &Fx, m: &Model, what: &str) {
    assert_eq!(f.fails(m, "graph_cohort"), format!("graph_cohort ({what})"));
}

#[test]
fn the_cohorts_fixture_has_the_shapes_the_cohort_tests_rely_on() {
    let f = cohort_fx();
    f.passes(&f.m);
    assert_eq!(f.m.cohorts.len(), 8);
    let ledger = hunks_of(&f.m, "src/ledger.rs");
    assert_eq!(ledger.len(), 2);
    assert_eq!(
        cohort_with(&f.m, &ledger[0].id),
        cohort_with(&f.m, &ledger[1].id)
    );
    let ping = cohort_with(&f.m, &hunk_id(&f.m, "src/ping.rs"));
    assert_eq!(f.m.cohorts[ping].hunks.len(), 2);
    assert!(
        !f.m.edges.iter().any(|e| matches!(
            e.kind,
            EdgeKind::MovedFrom | EdgeKind::SameEditAs | EdgeKind::DeviatesFrom
        ) && f.m.cohorts[ping].hunks.contains(&e.from)),
        "nothing joins ping and pong"
    );
    for path in [
        "src/money.rs",
        "src/stamp.rs",
        "src/probe.rs",
        "src/unit.rs",
        "notes/plan.txt",
    ] {
        let at = cohort_with(&f.m, &hunk_id(&f.m, path));
        assert_eq!(f.m.cohorts[at].hunks.len(), 1, "{path}");
    }
}

// ---- the count of cohorts and the sum of the lists, read first ----

#[test]
fn ten_million_cohorts_are_refused_by_count_before_any_list_is_read() {
    // The model has no JSON reader, so the vector is built. An entry with no
    // text and no hunks allocates nothing, so 10 million of them are 480 MB of
    // plain memory. A check that read the first entry would name it (no hunks,
    // an id that is not 64 digits): the count is read first.
    let f = cohort_fx();
    let mut m = f.m.clone();
    let empty = Cohort {
        id: String::new(),
        hunks: Vec::new(),
    };
    m.cohorts = vec![empty; 10_000_000];
    cohort_says(
        &f,
        &m,
        &format!("10000000 cohorts, at most {} hunks", m.hunks.len()),
    );
}

#[test]
fn one_cohort_more_than_the_hunks_is_refused_by_count_and_as_many_is_not() {
    let f = cohort_fx();
    let n = f.m.hunks.len();
    let empty = Cohort {
        id: String::new(),
        hunks: Vec::new(),
    };
    let mut m = f.m.clone();
    m.cohorts = vec![empty.clone(); n + 1];
    cohort_says(&f, &m, &format!("{} cohorts, at most {n} hunks", n + 1));
    // At the bound the count is not what refuses it: the sum is.
    m.cohorts = vec![empty; n];
    cohort_says(&f, &m, &format!("0 listed hunks, {n} hunks"));
}

#[test]
fn the_lists_must_hold_as_many_hunks_as_the_model_has_counted_before_any_entry() {
    let f = cohort_fx();
    let n = f.m.hunks.len();
    // A million entries in one list: the sum is read before any entry, so the
    // message is about the sum and not about the order or the ids.
    let mut m = f.m.clone();
    m.cohorts = vec![Cohort {
        id: "0".repeat(64),
        hunks: vec!["x".to_owned(); 1_000_000],
    }];
    cohort_says(&f, &m, &format!("1000000 listed hunks, {n} hunks"));
}

#[test]
fn a_hunk_in_no_cohort_is_refused_by_the_sum() {
    let f = cohort_fx();
    let n = f.m.hunks.len();
    let at = cohort_with(&f.m, &hunk_id(&f.m, "notes/plan.txt"));
    let m = recohort(&f.m, |c| {
        c.remove(at);
    });
    cohort_says(&f, &m, &format!("{} listed hunks, {n} hunks", n - 1));
}

#[test]
fn a_hunk_added_to_a_second_cohort_is_refused_by_the_sum() {
    let f = cohort_fx();
    let n = f.m.hunks.len();
    let plan = hunk_id(&f.m, "notes/plan.txt");
    let unit = hunk_id(&f.m, "src/unit.rs");
    let at = cohort_with(&f.m, &unit);
    let mut both = [plan, unit];
    both.sort();
    let m = recohort(&f.m, |c| c[at] = made(&[&both[0], &both[1]]));
    cohort_says(&f, &m, &format!("{} listed hunks, {n} hunks", n + 1));
}

#[test]
fn a_cohort_with_no_hunks_is_refused() {
    // The hunk of `plan` moves into the cohort of `unit`, and its own cohort is
    // left empty, with the honest id of an empty list. The sum is right and the
    // count of cohorts is not above the hunks.
    let f = cohort_fx();
    let plan = hunk_id(&f.m, "notes/plan.txt");
    let unit = hunk_id(&f.m, "src/unit.rs");
    let (pa, ua) = (cohort_with(&f.m, &plan), cohort_with(&f.m, &unit));
    let mut both = [plan, unit];
    both.sort();
    let m = recohort(&f.m, |c| {
        c[ua] = made(&[&both[0], &both[1]]);
        c[pa] = made(&[]);
    });
    cohort_says(&f, &m, &format!("cohort {pa}: no hunks"));
}

// ---- the id ----

#[test]
fn a_cohort_id_must_be_64_lowercase_hex_digits() {
    let f = cohort_fx();
    let at = 0;
    let honest = f.m.cohorts[at].id.clone();
    assert!(honest.bytes().any(|b| b.is_ascii_lowercase()));
    let upper = honest.to_ascii_uppercase();
    assert_ne!(upper, honest);
    let bad = [
        upper,
        honest[..63].to_owned(),
        format!("{honest}0"),
        format!("g{}", &honest[1..]),
        String::new(),
        "0".repeat(1_000_000),
    ];
    for id in bad {
        let m = recohort(&f.m, |c| c[at].id = id.clone());
        cohort_says(
            &f,
            &m,
            &format!("cohort {at}: id is not 64 lowercase hex digits"),
        );
    }
}

#[test]
fn a_cohort_id_must_be_the_hash_of_its_own_hunks() {
    let f = cohort_fx();
    for at in [0, 3, f.m.cohorts.len() - 1] {
        let other = f.m.cohorts[(at + 1) % f.m.cohorts.len()].id.clone();
        for id in [other, "0".repeat(64)] {
            let m = recohort(&f.m, |c| c[at].id = id.clone());
            cohort_says(
                &f,
                &m,
                &format!("cohort {at}: id is not the hash of its hunks"),
            );
        }
    }
}

#[test]
fn an_id_that_hashes_the_members_in_another_order_is_refused() {
    // The members of a cohort of two, listed descending, with the id of that
    // list. The order of the list is what is wrong, so the check of the order
    // refuses it and not the hash.
    let f = cohort_fx();
    let at = cohort_with(&f.m, &hunks_of(&f.m, "src/ledger.rs")[0].id);
    let mut desc = f.m.cohorts[at].hunks.clone();
    desc.reverse();
    let m = recohort(&f.m, |c| c[at] = made(&[&desc[0], &desc[1]]));
    cohort_says(
        &f,
        &m,
        &format!("cohort {at}: hunks are not ascending without repeats"),
    );
}

// ---- the lists ----

#[test]
fn a_hunk_listed_twice_in_one_cohort_is_refused() {
    // The ledger cohort lists its first hunk twice: the sum is right, the id is
    // the hash of that list, and the second hunk of the cohort is in none.
    let f = cohort_fx();
    let first =
        f.m.cohorts[cohort_with(&f.m, &hunks_of(&f.m, "src/ledger.rs")[0].id)].hunks[0].clone();
    let at = cohort_with(&f.m, &first);
    let m = recohort(&f.m, |c| c[at] = made(&[&first, &first]));
    cohort_says(
        &f,
        &m,
        &format!("cohort {at}: hunks are not ascending without repeats"),
    );
}

#[test]
fn an_unknown_hunk_id_is_refused() {
    let f = cohort_fx();
    // A cohort of one hunk lists an id no hunk has (64 digits, in order), and the
    // hunk it replaced is in none: the sum is right.
    let at = cohort_with(&f.m, &hunk_id(&f.m, "notes/plan.txt"));
    let unknown = format!("{:064x}", 7);
    assert!(f.m.hunks.iter().all(|h| h.id != unknown));
    let m = recohort(&f.m, |c| c[at] = made(&[&unknown]));
    cohort_says(
        &f,
        &m,
        &format!("cohort {at}: entry 0 is not a hunk of the model"),
    );
    // A text that is no id at all is refused the same way.
    let m = recohort(&f.m, |c| c[at] = made(&["not a hunk id"]));
    cohort_says(
        &f,
        &m,
        &format!("cohort {at}: entry 0 is not a hunk of the model"),
    );
}

#[test]
fn a_hunk_in_two_cohorts_is_refused() {
    // The cohort of `unit` lists the hunk of `plan` in place of its own. The sum
    // is right, and `unit` is in none.
    let f = cohort_fx();
    let plan = hunk_id(&f.m, "notes/plan.txt");
    let unit = hunk_id(&f.m, "src/unit.rs");
    let (pa, ua) = (cohort_with(&f.m, &plan), cohort_with(&f.m, &unit));
    let m = recohort(&f.m, |c| c[ua] = made(&[&plan]));
    let (first, second) = (pa.min(ua), pa.max(ua));
    cohort_says(
        &f,
        &m,
        &format!("cohort {second}: entry 0 is also in cohort {first}"),
    );
}

// ---- the joins ----

/// The first edge of the model whose two hunks are in two cohorts.
fn first_apart(m: &Model, kind: EdgeKind) -> (usize, usize, usize) {
    let (at, e) = m
        .edges
        .iter()
        .enumerate()
        .find(|(_, e)| {
            e.kind == kind
                && m.hunks.iter().any(|h| h.id == e.from)
                && cohort_with(m, &e.from) != cohort_with(m, &e.to)
        })
        .unwrap_or_else(|| panic!("no {kind:?} edge between two cohorts"));
    (at, cohort_with(m, &e.from), cohort_with(m, &e.to))
}

#[test]
fn two_hunks_of_one_changed_symbol_in_two_cohorts_are_refused() {
    let f = cohort_fx();
    let ledger = hunks_of(&f.m, "src/ledger.rs");
    let (a, b) = (ledger[0].id.clone(), ledger[1].id.clone());
    let at = cohort_with(&f.m, &a);
    let m = split(&f.m, at, &[&[&a], &[&b]]);
    // The two `defines` edges of the symbol: the second one seen is refused.
    let defines: Vec<usize> = m
        .edges
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind == EdgeKind::Defines && (e.from == a || e.from == b))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(defines.len(), 2);
    let (c0, c1) = (
        cohort_with(&m, &m.edges[defines[0]].from),
        cohort_with(&m, &m.edges[defines[1]].from),
    );
    cohort_says(
        &f,
        &m,
        &format!(
            "edge {}: a changed symbol is defined in cohort {c0} and in cohort {c1}",
            defines[1]
        ),
    );
}

#[test]
fn two_hunks_of_a_same_edit_group_in_two_cohorts_are_refused() {
    let f = cohort_fx();
    let sites: Vec<String> = (0..4)
        .map(|n| hunk_id(&f.m, &format!("src/sites/s{n}.rs")))
        .collect();
    let at = cohort_with(&f.m, &sites[0]);
    let mut all: Vec<&str> = f.m.cohorts[at].hunks.iter().map(String::as_str).collect();
    assert_eq!(all.len(), 4);
    let last = all.pop().expect("a hunk");
    let m = split(&f.m, at, &[&all, &[last]]);
    let (e, a, b) = first_apart(&m, EdgeKind::SameEditAs);
    cohort_says(
        &f,
        &m,
        &format!("edge {e}: same_edit_as joins hunks of cohorts {a} and {b}"),
    );
}

#[test]
fn a_moved_pair_in_two_cohorts_is_refused() {
    let f = rich();
    let e = kind_at(&f.m, EdgeKind::MovedFrom);
    let (from, to) = (f.m.edges[e].from.clone(), f.m.edges[e].to.clone());
    let at = cohort_with(&f.m, &from);
    assert_eq!(at, cohort_with(&f.m, &to));
    assert_eq!(f.m.cohorts[at].hunks.len(), 2);
    let m = split(&f.m, at, &[&[&from], &[&to]]);
    let (e, a, b) = first_apart(&m, EdgeKind::MovedFrom);
    cohort_says(
        &f,
        &m,
        &format!("edge {e}: moved_from joins hunks of cohorts {a} and {b}"),
    );
}

#[test]
fn a_deviant_in_a_cohort_of_its_own_is_refused() {
    let f = group();
    let e = kind_at(&f.m, EdgeKind::DeviatesFrom);
    let deviant = f.m.edges[e].from.clone();
    let at = cohort_with(&f.m, &deviant);
    let rest: Vec<&str> = f.m.cohorts[at]
        .hunks
        .iter()
        .map(String::as_str)
        .filter(|h| *h != deviant)
        .collect();
    assert!(rest.len() > 1);
    let m = split(&f.m, at, &[&rest, &[&deviant]]);
    let (e, a, b) = first_apart(&m, EdgeKind::DeviatesFrom);
    cohort_says(
        &f,
        &m,
        &format!("edge {e}: deviates_from joins hunks of cohorts {a} and {b}"),
    );
}

#[test]
fn the_honest_models_of_the_other_scenarios_pass_the_cohort_check() {
    for f in [rich(), group(), docs(), symbols(), cover()] {
        f.passes(&f.m);
    }
}

// ---- what the recompute alone catches ----

#[test]
fn a_cohort_moved_in_the_list_fails_the_recompute() {
    let f = cohort_fx();
    let m = recohort(&f.m, |c| {
        let first = c.remove(0);
        c.push(first);
    });
    f.recompute_fails(&m, "cohorts");
    let m = recohort(&f.m, |c| c.reverse());
    f.recompute_fails(&m, "cohorts");
}

#[test]
fn two_cohorts_in_the_order_the_uses_edge_forbids_fail_the_recompute() {
    // `format_cents` (money) is used by `stamp_label` (stamp): money comes first.
    // The two are swapped, every list and id is still right.
    let f = cohort_fx();
    let money = cohort_with(&f.m, &hunk_id(&f.m, "src/money.rs"));
    let stamp = cohort_with(&f.m, &hunk_id(&f.m, "src/stamp.rs"));
    assert!(money < stamp);
    let m = recohort(&f.m, |c| c.swap(money, stamp));
    f.recompute_fails(&m, "cohorts");
}

#[test]
fn two_cohorts_merged_fail_the_recompute() {
    // `probe` and `unit` are two cohorts, because an `inferred` use neither joins
    // nor orders. One cohort of both has the right id and breaks no join.
    let f = cohort_fx();
    let (p, u) = (hunk_id(&f.m, "src/probe.rs"), hunk_id(&f.m, "src/unit.rs"));
    let (pa, ua) = (cohort_with(&f.m, &p), cohort_with(&f.m, &u));
    let mut both = [p, u];
    both.sort();
    let m = recohort(&f.m, |c| {
        c[pa.min(ua)] = made(&[&both[0], &both[1]]);
        c.remove(pa.max(ua));
    });
    f.recompute_fails(&m, "cohorts");
}

#[test]
fn a_cycle_cohort_split_in_two_fails_the_recompute() {
    // `ping` and `pong` are one cohort by a cycle of uses, and no edge joins
    // them, so the two lists of one are well formed.
    let f = cohort_fx();
    let at = cohort_with(&f.m, &hunk_id(&f.m, "src/ping.rs"));
    let (a, b) = (
        f.m.cohorts[at].hunks[0].clone(),
        f.m.cohorts[at].hunks[1].clone(),
    );
    let m = split(&f.m, at, &[&[&a], &[&b]]);
    f.recompute_fails(&m, "cohorts");
}

// ---- clause nodes and `in_clause` edges (M3.1 Task 51, R99) ----
//
// The honest model is the `governance_clauses` scenario: 16 clause nodes, each
// with one `in_clause` edge from its hunk. Each test forges one rule. The model
// has no JSON reader, so a forged field is a value of the Rust type. A rule that
// reads the text of a file (the lines of a span) is `check_graph_bytes`'s; every
// other rule is `check_clauses`'s or the loop over the edges' in `check_graph`.

use crate::model::clause_stage::{json_len, node_bytes};
use crate::model::graph::ClauseFields;
use crate::model::markdown::{BlockKind, Container, MAX_MARKDOWN_SIDE_BYTES};

/// A change to an edge or a node, with a name to say which one failed.
type EdgeChange = Box<dyn Fn(&mut Edge)>;
type NodeChange = Box<dyn Fn(&mut Node)>;

fn clauses_fx() -> Fx {
    fx(review_testkit::governance_clauses())
}

fn cf(n: &mut Node) -> &mut ClauseFields {
    n.clause.as_mut().expect("a clause node")
}

fn clause_where(m: &Model, what: &str, pick: impl Fn(&Node, &ClauseFields) -> bool) -> usize {
    m.nodes
        .iter()
        .position(|n| {
            n.kind == NodeKind::Clause && pick(n, n.clause.as_ref().expect("clause fields"))
        })
        .unwrap_or_else(|| panic!("no clause node: {what}"))
}

/// The removed table row of `AGENTS.md`: old side, line 12, under two headings.
/// Its hunk is hunk 1 (old line 12, no new lines).
fn row(m: &Model) -> usize {
    clause_where(m, "row", |n, c| {
        n.path == "AGENTS.md" && c.block_kind == BlockKind::TableRow
    })
}

/// The added paragraph of `AGENTS.md` under `Releases`: new side, line 19, under
/// two headings. Its hunk is hunk 2 (new lines 16 to 19).
fn releases(m: &Model) -> usize {
    clause_where(m, "releases", |n, c| {
        n.path == "AGENTS.md"
            && c.block_kind == BlockKind::Paragraph
            && c.heading_path.len() == 2
            && n.state == DocState::Added
    })
}

/// The last list item of the added note: file 3, new side, line 5 of 6.
fn last_item(m: &Model) -> usize {
    clause_where(m, "last item", |n, c| {
        n.path == "docs/adr/0102-added.md" && c.span.start == 5
    })
}

/// A paragraph of the deleted note: file 2, old side only.
fn retired(m: &Model) -> usize {
    clause_where(m, "retired", |n, c| {
        n.path == "docs/adr/0101-retired.md" && c.span.start == 4
    })
}

/// The model with clause node `at` changed, its edges following a new id, and
/// the nodes and edges sorted. The index of the node in the new model comes too.
fn retouch_clause(m: &Model, at: usize, change: impl FnOnce(&mut Node)) -> (Model, usize) {
    let mut m = m.clone();
    let old = m.nodes[at].id.clone();
    change(&mut m.nodes[at]);
    let new = m.nodes[at].id.clone();
    for e in &mut m.edges {
        if e.to == old {
            e.to = new.clone();
        }
    }
    let m = sorted(m);
    let i = node_by_id(&m, &new);
    (m, i)
}

/// The model with the span of clause node `at` and the evidence of its edges
/// set to `span`.
fn respan(m: &Model, at: usize, span: Span) -> (Model, usize) {
    let id = m.nodes[at].id.clone();
    let mut m = m.clone();
    cf(&mut m.nodes[at]).span = span;
    for e in m.edges.iter_mut().filter(|e| e.to == id) {
        e.evidence = vec![span];
    }
    let i = node_by_id(&m, &id);
    (m, i)
}

/// Asserts that clause node `at`, changed, is refused by `graph_clause` at that
/// node with `what`.
fn node_refused(f: &Fx, at: usize, change: impl FnOnce(&mut Node), what: &str) {
    let (m, i) = retouch_clause(&f.m, at, change);
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &format!("node {i}: {what}"));
}

/// The model with the `in_clause` edge into `to` changed and sorted, and the
/// index of that edge in it.
fn retouch_edge(m: &Model, to: &str, change: impl FnOnce(&mut Edge)) -> (Model, usize) {
    let mut m = m.clone();
    let at = m
        .edges
        .iter()
        .position(|e| e.kind == EdgeKind::InClause && e.to == to)
        .expect("an in_clause edge");
    change(&mut m.edges[at]);
    let (from, to) = (m.edges[at].from.clone(), m.edges[at].to.clone());
    let m = sorted(m);
    let at = m
        .edges
        .iter()
        .position(|e| e.kind == EdgeKind::InClause && e.from == from && e.to == to)
        .expect("the edge is still there");
    (m, at)
}

/// Asserts that the `in_clause` edge into clause node `at`, changed, is refused
/// with `code` and `what` (the text after the code, in the parentheses).
fn edge_refused(f: &Fx, at: usize, change: impl FnOnce(&mut Edge), code: &str, what: &str) {
    let to = f.m.nodes[at].id.clone();
    let (m, e) = retouch_edge(&f.m, &to, change);
    let got = f.fails(&m, code);
    says(got, code, &what.replace("{e}", &e.to_string()));
}

fn hunk_at(m: &Model, i: usize) -> String {
    m.hunks[i].id.clone()
}

fn clause_counts(m: &Model) -> (usize, usize) {
    (
        m.nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Clause)
            .count(),
        m.edges
            .iter()
            .filter(|e| e.kind == EdgeKind::InClause)
            .count(),
    )
}

fn clause_bytes(m: &Model) -> usize {
    m.nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Clause)
        .map(node_bytes)
        .sum()
}

/// The model passes the checks that do not rebuild it, and fails the rebuild in
/// `part`: the check cannot know the forged value is wrong, the recompute does.
fn only_the_recompute_knows(f: &Fx, m: &Model, part: &str) {
    f.recompute_fails(m, part);
}

#[test]
fn the_clause_fixture_has_the_shapes_the_tests_below_rely_on() {
    let f = clauses_fx();
    let m = &f.m;
    assert_eq!(clause_counts(m), (16, 16));
    let h = |i: usize| {
        let h = &m.hunks[i];
        (h.file, h.old_start, h.old_len, h.new_start, h.new_len)
    };
    assert_eq!(h(0), (0, 2, 1, 2, 1));
    assert_eq!(h(1), (0, 12, 1, 12, 0));
    assert_eq!(h(2), (0, 17, 0, 16, 4));
    assert_eq!(h(5), (3, 0, 0, 0, 6));
    let span = |at: usize| m.nodes[at].clause.as_ref().expect("fields").span;
    assert_eq!(
        span(row(m)),
        Span {
            file: 0,
            side: SpanSide::Old,
            start: 12,
            len: 1
        }
    );
    assert_eq!(
        span(releases(m)),
        Span {
            file: 0,
            side: SpanSide::New,
            start: 19,
            len: 1
        }
    );
    assert_eq!(span(last_item(m)).file, 3);
    assert_eq!(span(retired(m)).file, 2);
    assert_eq!(
        m.nodes[row(m)].clause.as_ref().unwrap().heading_path.len(),
        2
    );
    assert_eq!(
        m.nodes[releases(m)].clause.as_ref().unwrap().heading_path,
        ["Working rules", "Releases"]
    );
    assert!(m.files[2].new_path_bytes_hex.is_none(), "a deleted file");
    assert_eq!(m.files[6].new_path.as_deref(), Some("docs/guide.md"));
    assert_eq!(
        m.files[5].new_path.as_deref(),
        Some("docs/adr/0104-data.txt")
    );
}

// ---- the honest models ----

#[test]
fn the_honest_clause_models_pass_the_whole_check() {
    let f = clauses_fx();
    f.passes(&f.m);
}

#[test]
fn a_clause_that_spans_two_hunks_has_two_edges_and_passes() {
    let block = |a: &str, e: &str| {
        format!("# Notes\n\n```\n{a}\nline b\nline c\nline d\n{e}\n```\n").into_bytes()
    };
    let mut repo = RepoBuilder::new();
    repo.write("docs/adr/0500-block.md", &block("line a", "line e"));
    let base = repo.commit("base");
    repo.write("docs/adr/0500-block.md", &block("line A", "line E"));
    let head = repo.commit("head");
    let f = fx(Scenario { repo, base, head });
    assert_eq!(clause_counts(&f.m), (2, 4));
    f.passes(&f.m);
}

// ---- counts: before any node or edge is read ----

#[test]
fn more_clause_nodes_than_the_cap_are_refused_by_count_before_any_node_is_read() {
    // Every id here is wrong and no edge uses a node: a check that read a node
    // first, or that compared the nodes with the edges first, would say another
    // code.
    let f = clauses_fx();
    let one = f.m.nodes[releases(&f.m)].clone();
    let mut m = f.m.clone();
    m.nodes = (0..=MAX_CLAUSE_NODES)
        .map(|i| Node {
            id: format!("{i:064x}"),
            ..one.clone()
        })
        .collect();
    let got = f.fails(&m, "graph_clause");
    says(
        got,
        "graph_clause",
        &format!(
            "{} clause nodes, at most {MAX_CLAUSE_NODES}",
            MAX_CLAUSE_NODES + 1
        ),
    );
    // At the cap the nodes are not too many: the count is not what refuses them.
    m.nodes.truncate(MAX_CLAUSE_NODES);
    let got = message(f.independent(&m, &Options::default()));
    assert!(!got.contains("clause nodes, at most"), "{got}");
}

#[test]
fn more_in_clause_edges_than_the_cap_are_refused_by_count_before_any_edge_is_read() {
    let f = clauses_fx();
    let mut m = f.m.clone();
    let others = m
        .edges
        .iter()
        .filter(|e| e.kind != EdgeKind::InClause)
        .count();
    let one = m.edges[kind_at(&m, EdgeKind::InClause)].clone();
    // The same edge over and over: a check that read an edge would find the
    // order, not the count.
    m.edges.retain(|e| e.kind != EdgeKind::InClause);
    m.edges.extend((0..=MAX_CLAUSE_EDGES).map(|_| one.clone()));
    m.edges.sort();
    assert_eq!(m.edges.len(), others + MAX_CLAUSE_EDGES + 1);
    let got = f.fails(&m, "graph_clause");
    says(
        got,
        "graph_clause",
        &format!(
            "{} in_clause edges, at most {MAX_CLAUSE_EDGES}",
            MAX_CLAUSE_EDGES + 1
        ),
    );
    // One `in_clause` edge fewer. The last edge of the list is a `clause_matches`
    // edge (M3.2), so it is not that one that goes.
    let last = m
        .edges
        .iter()
        .rposition(|e| e.kind == EdgeKind::InClause)
        .expect("an in_clause edge");
    m.edges.remove(last);
    let got = message(f.independent(&m, &Options::default()));
    assert!(!got.contains("in_clause edges, at most"), "{got}");
}

#[test]
fn the_bytes_of_the_clause_nodes_are_bounded_by_their_length_before_any_hex_is_decoded() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let total = clause_bytes(&f.m);
    let said = |n: usize| {
        format!("{n} bytes of paths, headings and containers, at most {MAX_CLAUSE_BYTES}")
    };
    // 10 MiB of digits in one field, in each of the four strings a node repeats.
    // A check that decoded one would say `path_bytes_hex` or `path` instead.
    let huge = "a".repeat(10 << 20);
    for which in 0..4 {
        let mut m = f.m.clone();
        let n = &mut m.nodes[at];
        match which {
            0 => n.path_bytes_hex = huge.clone(),
            1 => n.path = huge.clone(),
            2 => cf(n).heading_path = vec![huge.clone()],
            _ => cf(n).heading_path_hex = vec![huge.clone()],
        }
        let got = f.fails(&m, "graph_clause");
        says(got, "graph_clause", &said(clause_bytes(&m)));
    }
    // Exactly the budget is not too many: another check refuses the node, and
    // one byte more is the budget's.
    let pad = MAX_CLAUSE_BYTES - (total - json_len(&f.m.nodes[at].path));
    let mut m = f.m.clone();
    m.nodes[at].path = "x".repeat(pad);
    assert_eq!(clause_bytes(&m), MAX_CLAUSE_BYTES);
    let got = message(f.independent(&m, &Options::default()));
    assert!(!got.contains("bytes of paths"), "{got}");
    m.nodes[at].path = "x".repeat(pad + 1);
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &said(MAX_CLAUSE_BYTES + 1));
}

/// The containers of a node count to the budget: 14 bytes of JSON for each
/// `block_quote` (13 for the name and its quotes, one for the comma), with a
/// short path and no heading.
#[test]
fn the_containers_of_the_clause_nodes_count_to_the_byte_bound() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let said = |n: usize| {
        format!("{n} bytes of paths, headings and containers, at most {MAX_CLAUSE_BYTES}")
    };
    let over = MAX_CLAUSE_BYTES / 14 + 1;
    assert!(over * 14 > MAX_CLAUSE_BYTES);
    let mut m = f.m.clone();
    cf(&mut m.nodes[at]).containers = vec![Container::BlockQuote; over];
    assert!(clause_bytes(&m) >= over * 14);
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &said(clause_bytes(&m)));
    // Exactly the budget is not too many; one byte of path more is.
    let mut m = f.m.clone();
    cf(&mut m.nodes[at]).containers = vec![Container::BlockQuote; 500_000];
    assert!(clause_bytes(&m) >= 500_000 * 14);
    let pad = MAX_CLAUSE_BYTES - (clause_bytes(&m) - json_len(&m.nodes[at].path));
    m.nodes[at].path = "x".repeat(pad);
    assert_eq!(clause_bytes(&m), MAX_CLAUSE_BYTES);
    let got = message(f.independent(&m, &Options::default()));
    assert!(!got.contains("bytes of paths"), "{got}");
    m.nodes[at].path = "x".repeat(pad + 1);
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &said(MAX_CLAUSE_BYTES + 1));
}

#[test]
fn a_backslash_and_a_quote_count_two_bytes_of_the_budget() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let total = clause_bytes(&f.m);
    let pad = MAX_CLAUSE_BYTES - (total - json_len(&f.m.nodes[at].path));
    // Half as many characters that take two bytes each: exactly the budget.
    let mut m = f.m.clone();
    m.nodes[at].path = "\\".repeat(pad / 2);
    if pad % 2 == 1 {
        m.nodes[at].path.push('x');
    }
    assert_eq!(clause_bytes(&m), MAX_CLAUSE_BYTES);
    m.nodes[at].path.push('x');
    let got = f.fails(&m, "graph_clause");
    says(
        got,
        "graph_clause",
        &format!(
            "{} bytes of paths, headings and containers, at most {MAX_CLAUSE_BYTES}",
            MAX_CLAUSE_BYTES + 1
        ),
    );
}

#[test]
fn the_node_list_bound_admits_the_most_clause_nodes_the_stage_makes() {
    // 20,000 clause nodes, each with its edge, are an honest size: the length
    // bound on the whole list leaves room for them. Every clone has its own id
    // and the span of the original, so only the recompute could refuse them.
    let f = clauses_fx();
    let at = releases(&f.m);
    let (one, from) = (f.m.nodes[at].clone(), hunk_at(&f.m, 2));
    let mut m = f.m.clone();
    for i in 0..MAX_CLAUSE_NODES - 16 {
        let id = format!("{:064x}", i + 1);
        m.nodes.push(Node {
            id: id.clone(),
            ..one.clone()
        });
        m.edges.push(
            Edge::new(
                EdgeKind::InClause,
                from.clone(),
                id,
                Provenance::Deterministic,
                vec![one.clone().clause.expect("fields").span],
                1,
                None,
            )
            .expect("an edge"),
        );
    }
    let m = sorted(m);
    assert_eq!(clause_counts(&m).0, MAX_CLAUSE_NODES);
    f.independent(&m, &Options::default())
        .unwrap_or_else(|e| panic!("20,000 clause nodes: {e}"));
}

#[test]
fn the_clause_codes_of_incomplete_are_known_and_a_forged_one_fails_the_recompute() {
    let f = clauses_fx();
    for codes in [
        &["clause_nodes"][..],
        &["clause_edges"],
        &["clause_bytes"],
        &["clause_bytes", "clause_edges", "clause_nodes"],
    ] {
        let mut m = f.m.clone();
        m.graph.incomplete = codes.iter().map(|c| (*c).to_owned()).collect();
        only_the_recompute_knows(&f, &m, "graph");
    }
}

// ---- graph_clause: the fields of a node ----

#[test]
fn a_clause_node_needs_its_clause_fields_and_no_symbol_fields() {
    let f = clauses_fx();
    node_refused(&f, releases(&f.m), |n| n.clause = None, "clause fields");
    node_refused(
        &f,
        releases(&f.m),
        |n| n.symbol = forged_symbol(0, NodeKind::ChangedSymbol, DocState::Added).symbol,
        "clause fields",
    );
}

/// Clause fields that cost a lot to count: 3,000,000 container names.
fn heavy_clause_fields() -> ClauseFields {
    ClauseFields {
        side: SpanSide::New,
        block_kind: BlockKind::Paragraph,
        containers: vec![Container::BlockQuote; 3_000_000],
        heading_path: Vec::new(),
        heading_path_hex: Vec::new(),
        heading_cut: None,
        text_digest: "0".repeat(64),
        span: Span {
            file: 0,
            side: SpanSide::New,
            start: 0,
            len: 1,
        },
        byte_start: 0,
        byte_len: 1,
        wording: None,
    }
}

/// F3 of the review of M3.1: only a clause node may carry `clause` fields. A
/// doc, a changed symbol, an affected symbol or a test node with them is
/// refused by `graph_clause` before the bytes of the clause nodes are counted,
/// so the 8 MiB byte budget cannot be skipped by using another kind.
#[test]
fn a_node_of_another_kind_with_clause_fields_is_graph_clause_before_any_byte_count() {
    let sym = symbols();
    let renamed = rename_fx();
    let cov = cover();
    let cases: [(&Fx, NodeKind); 4] = [
        (&sym, NodeKind::Doc),
        (&sym, NodeKind::ChangedSymbol),
        (&renamed, NodeKind::AffectedSymbol),
        (&cov, NodeKind::Test),
    ];
    for (f, kind) in cases {
        let at =
            f.m.nodes
                .iter()
                .position(|n| n.kind == kind)
                .unwrap_or_else(|| panic!("no {kind:?} node"));
        let mut m = f.m.clone();
        m.nodes[at].clause = Some(heavy_clause_fields());
        let got = f.fails(&m, "graph_clause");
        says(
            got,
            "graph_clause",
            &format!("node {at}: clause fields on a node that is not a clause"),
        );
    }
}

/// A clause node with `symbol` fields, and clause fields that would break the
/// byte budget: the refusal is the fields, not the count of bytes.
#[test]
fn a_clause_node_with_symbol_fields_is_refused_before_any_byte_count() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let mut m = f.m.clone();
    cf(&mut m.nodes[at]).containers = vec![Container::BlockQuote; 3_000_000];
    m.nodes[at].symbol = forged_symbol(0, NodeKind::ChangedSymbol, DocState::Added).symbol;
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &format!("node {at}: clause fields"));
}

#[test]
fn a_clause_node_that_no_edge_uses_is_graph_clause() {
    // The edge of the node is gone and a spare edge keeps the counts level, so
    // the refusal is the rule of the node and not the count of nodes and edges.
    let f = clauses_fx();
    let (at, other) = (row(&f.m), releases(&f.m));
    let id = f.m.nodes[at].id.clone();
    let mut m = f.m.clone();
    m.edges
        .retain(|e| !(e.kind == EdgeKind::InClause && e.to == id));
    let spare = Edge::new(
        EdgeKind::InClause,
        hunk_at(&m, 0),
        m.nodes[other].id.clone(),
        Provenance::Deterministic,
        vec![m.nodes[other].clause.as_ref().expect("fields").span],
        1,
        None,
    )
    .expect("an edge");
    m.edges.push(spare);
    let m = sorted(m);
    let got = f.fails(&m, "graph_clause");
    says(
        got,
        "graph_clause",
        &format!("node {}: no edge", node_by_id(&m, &id)),
    );
}

#[test]
fn a_clause_id_is_64_lowercase_hex_digits() {
    let f = clauses_fx();
    let id = f.m.nodes[releases(&f.m)].id.clone();
    for bad in [
        id[..63].to_owned(),
        format!("{id}0"),
        id.to_uppercase(),
        format!("g{}", &id[1..]),
        String::new(),
    ] {
        node_refused(&f, releases(&f.m), |n| n.id = bad.clone(), "id");
    }
}

#[test]
fn the_state_of_a_clause_follows_its_side() {
    let f = clauses_fx();
    // An added clause is on the new side and a removed one on the old.
    for state in [
        DocState::Removed,
        DocState::Modified,
        DocState::Deleted,
        DocState::Unchanged,
    ] {
        node_refused(&f, releases(&f.m), |n| n.state = state, "state");
    }
    for state in [
        DocState::Added,
        DocState::Modified,
        DocState::Deleted,
        DocState::Unchanged,
    ] {
        node_refused(&f, row(&f.m), |n| n.state = state, "state");
    }
}

#[test]
fn the_side_of_a_clause_is_the_side_of_its_span() {
    let f = clauses_fx();
    node_refused(&f, releases(&f.m), |n| cf(n).side = SpanSide::Old, "side");
    node_refused(&f, row(&f.m), |n| cf(n).side = SpanSide::New, "side");
    node_refused(
        &f,
        releases(&f.m),
        |n| cf(n).span.side = SpanSide::Old,
        "side",
    );
}

#[test]
fn the_byte_range_of_a_clause_cannot_overflow() {
    let f = clauses_fx();
    node_refused(
        &f,
        releases(&f.m),
        |n| {
            cf(n).byte_start = usize::MAX;
            cf(n).byte_len = 1;
        },
        "byte range",
    );
    node_refused(
        &f,
        releases(&f.m),
        |n| {
            cf(n).byte_start = 1;
            cf(n).byte_len = usize::MAX;
        },
        "byte range",
    );
}

#[test]
fn the_path_hex_of_a_clause_is_lowercase_hex_and_bounded_before_it_is_decoded() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let good = f.m.nodes[at].path_bytes_hex.clone();
    let cases = [
        good.to_uppercase(),
        format!("{good}0"),
        "zz".to_owned(),
        String::new(),
        // 4,097 bytes of path: one past `MAX_PATH_BYTES`, the bound of the hex.
        "61".repeat(2 * 4096 / 2 + 1),
        // A megabyte of digits, under the 8 MiB the byte budget allows: only the
        // bound on the field refuses it, and a check that decoded first would
        // say `path`.
        "a".repeat(1 << 20),
    ];
    for bad in cases {
        node_refused(&f, at, |n| n.path_bytes_hex = bad.clone(), "path_bytes_hex");
    }
}

#[test]
fn the_path_text_of_a_clause_is_the_escape_of_its_bytes() {
    let f = clauses_fx();
    let at = releases(&f.m);
    for bad in ["AGENTS.mdx", "agents.md", "AGENTS.md\n", ""] {
        node_refused(&f, at, |n| n.path = bad.to_owned(), "path");
    }
    // A path that is exactly at the longest the engine keeps (4,096 bytes) passes
    // the field checks and is refused by the file it names.
    let long = "a".repeat(4096);
    node_refused(
        &f,
        at,
        |n| {
            n.path = long.clone();
            n.path_bytes_hex = hex(long.as_bytes());
        },
        "span path",
    );
}

#[test]
fn a_clause_has_as_many_heading_texts_as_heading_sources() {
    let f = clauses_fx();
    node_refused(
        &f,
        releases(&f.m),
        |n| {
            cf(n).heading_path_hex.pop();
        },
        "heading_path and heading_path_hex differ in length",
    );
    node_refused(
        &f,
        releases(&f.m),
        |n| {
            cf(n).heading_path.pop();
        },
        "heading_path and heading_path_hex differ in length",
    );
}

#[test]
fn a_clause_has_at_most_six_headings_counted_before_any_is_read() {
    let f = clauses_fx();
    let at = releases(&f.m);
    // Seven entries, and the seventh is not hex at all: the count comes first.
    node_refused(
        &f,
        at,
        |n| {
            let c = cf(n);
            for _ in 0..5 {
                c.heading_path.push("zz".to_owned());
                c.heading_path_hex.push("zz".to_owned());
            }
        },
        "7 headings, at most 6",
    );
    // Six are the most the parser keeps, and they are well formed: the recompute
    // is what finds that the clause has no such headings.
    let (m, _) = retouch_clause(&f.m, at, |n| {
        let c = cf(n);
        while c.heading_path.len() < 6 {
            c.heading_path.push("Deep".to_owned());
            c.heading_path_hex.push(hex(b"Deep"));
        }
    });
    only_the_recompute_knows(&f, &m, "nodes");
}

#[test]
fn a_heading_entry_is_lowercase_hex_of_valid_utf8_and_at_most_256_bytes() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let cases = [
        hex(b"Releases").to_uppercase(),
        format!("{}0", hex(b"Releases")),
        "zz".to_owned(),
        // Not UTF-8: the text of a heading is a `str`.
        "ff".to_owned(),
    ];
    for bad in cases {
        node_refused(
            &f,
            at,
            |n| cf(n).heading_path_hex[1] = bad.clone(),
            "heading_path_hex 1",
        );
    }
    // 256 bytes is the most the stage keeps: it passes the checks of the node.
    let (m, _) = retouch_clause(&f.m, at, |n| {
        cf(n).heading_path[1] = "a".repeat(256);
        cf(n).heading_path_hex[1] = "61".repeat(256);
    });
    only_the_recompute_knows(&f, &m, "nodes");
}

#[test]
fn a_heading_entry_over_256_bytes_is_refused_by_its_length_before_it_is_decoded() {
    // A decoded entry of 257 bytes or a megabyte is not text the stage could have
    // kept, and it would say the same of it: the refusal has a message of its own,
    // so that a check that decoded the hex first is seen.
    let f = clauses_fx();
    let at = releases(&f.m);
    for digits in [514usize, 4_000, 1 << 20, 4 << 20] {
        node_refused(
            &f,
            at,
            |n| cf(n).heading_path_hex[1] = "61".repeat(digits / 2),
            "heading_path_hex 1: over 256 bytes",
        );
    }
    // Not hex at all and just as long: the length comes first.
    node_refused(
        &f,
        at,
        |n| cf(n).heading_path_hex[1] = "zz".repeat(1 << 19),
        "heading_path_hex 1: over 256 bytes",
    );
}

#[test]
fn the_text_of_a_heading_is_the_text_the_stage_shows_for_its_bytes() {
    let f = clauses_fx();
    let at = releases(&f.m);
    for bad in ["Releasez", "releases", "Releases ", "", "Re\nleases"] {
        node_refused(
            &f,
            at,
            |n| cf(n).heading_path[1] = bad.to_owned(),
            "heading_path 1",
        );
    }
    // The text of bytes with a control character is the escape, never the raw
    // character: the escape passes and the raw text does not.
    node_refused(
        &f,
        at,
        |n| {
            cf(n).heading_path[0] = "Work\ning".to_owned();
            cf(n).heading_path_hex[0] = hex(b"Work\ning");
        },
        "heading_path 0",
    );
    let (m, _) = retouch_clause(&f.m, at, |n| {
        cf(n).heading_path[0] = escape_text(b"Work\ning");
        cf(n).heading_path_hex[0] = hex(b"Work\ning");
    });
    only_the_recompute_knows(&f, &m, "nodes");
}

/// The check of a heading does not look for the second cut of `shown_heading`
/// (at 1,024 escaped bytes), because at most 256 source bytes never reach it. That
/// holds if no character escapes to more than four bytes for each byte it has.
#[test]
fn no_character_escapes_to_more_than_four_bytes_for_each_byte_it_has() {
    let mut buf = [0u8; 4];
    for c in '\0'..=char::MAX {
        let bytes = c.encode_utf8(&mut buf).as_bytes();
        assert!(
            escape_text(bytes).len() <= 4 * bytes.len(),
            "{:x}",
            c as u32
        );
    }
}

#[test]
fn heading_cut_is_true_only_where_an_entry_could_have_been_cut() {
    let f = clauses_fx();
    let at = releases(&f.m);
    // Never `false`, and never `true` for headings too short to have been cut at
    // 256 bytes (a cut on a character boundary leaves at least 253).
    for bad in [Some(false), Some(true)] {
        node_refused(&f, at, |n| cf(n).heading_cut = bad, "heading_cut");
    }
    let long = |len: usize| {
        retouch_clause(&f.m, at, |n| {
            cf(n).heading_path[0] = "a".repeat(len);
            cf(n).heading_path_hex[0] = "61".repeat(len);
            cf(n).heading_cut = Some(true);
        })
    };
    let (m, i) = long(252);
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &format!("node {i}: heading_cut"));
    for len in [253, 256] {
        let (m, _) = long(len);
        only_the_recompute_knows(&f, &m, "nodes");
    }
}

#[test]
fn a_clause_has_at_most_as_many_containers_as_a_side_has_bytes() {
    let f = clauses_fx();
    let at = releases(&f.m);
    node_refused(
        &f,
        at,
        |n| cf(n).containers = vec![Container::BlockQuote; MAX_MARKDOWN_SIDE_BYTES + 1],
        "containers",
    );
    let (m, _) = retouch_clause(&f.m, at, |n| {
        cf(n).containers = vec![Container::BlockQuote; MAX_MARKDOWN_SIDE_BYTES];
    });
    only_the_recompute_knows(&f, &m, "nodes");
}

#[test]
fn a_text_digest_is_64_lowercase_hex_digits() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let digest = f.m.nodes[at]
        .clause
        .as_ref()
        .expect("fields")
        .text_digest
        .clone();
    for bad in [
        digest[..63].to_owned(),
        format!("{digest}0"),
        digest.to_uppercase(),
        format!("g{}", &digest[1..]),
        String::new(),
    ] {
        node_refused(&f, at, |n| cf(n).text_digest = bad.clone(), "text_digest");
    }
}

// ---- graph_clause: the span of a node ----

#[test]
fn the_span_of_a_clause_is_in_a_file_of_the_model() {
    let f = clauses_fx();
    let files = f.m.files.len();
    node_refused(&f, releases(&f.m), |n| cf(n).span.file = files, "span file");
    node_refused(
        &f,
        releases(&f.m),
        |n| cf(n).span.file = usize::MAX,
        "span file",
    );
}

#[test]
fn the_span_of_a_clause_is_in_the_file_that_has_the_path_of_the_node_on_that_side() {
    let f = clauses_fx();
    // Another file of the model, with a path of its own.
    node_refused(&f, releases(&f.m), |n| cf(n).span.file = 1, "span path");
    // A node at the path of another file.
    node_refused(
        &f,
        releases(&f.m),
        |n| {
            n.path = "docs/adr/0100-example.md".to_owned();
            n.path_bytes_hex = hex(n.path.as_bytes());
        },
        "span path",
    );
    // The new side of a deleted file: it has no new path.
    node_refused(
        &f,
        retired(&f.m),
        |n| {
            n.state = DocState::Added;
            let c = cf(n);
            c.side = SpanSide::New;
            c.span.side = SpanSide::New;
        },
        "span path",
    );
}

/// A clause node for the file at `path`, forged to look like the one under
/// `Releases`, with an edge from the first hunk of the file, over its new lines.
/// `bytes` is the byte range of the first changed line, so the text of the file
/// agrees with the span and only the rule of the gate is broken.
fn smuggled(f: &Fx, path: &str, bytes: (usize, usize)) -> (Model, usize) {
    let mut m = f.m.clone();
    let h = hunk_of(&m, path).clone();
    let mut n = m.nodes[releases(&m)].clone();
    n.id = format!("{:064x}", 7);
    n.path = path.to_owned();
    n.path_bytes_hex = hex(path.as_bytes());
    let span = new_span(&h);
    cf(&mut n).span = span;
    (cf(&mut n).byte_start, cf(&mut n).byte_len) = bytes;
    let e = Edge::new(
        EdgeKind::InClause,
        h.id.clone(),
        n.id.clone(),
        Provenance::Deterministic,
        vec![span],
        1,
        None,
    )
    .expect("an edge");
    m.nodes.push(n);
    m.edges.push(e);
    let m = sorted(m);
    let i = node_by_id(&m, &format!("{:064x}", 7));
    (m, i)
}

#[test]
fn a_clause_node_in_a_file_that_is_not_governance_is_graph_clause() {
    // `docs/guide.md` is Markdown of content kind `prose`: the gate of the stage
    // refuses it, and so must the check.
    let f = clauses_fx();
    let (m, i) = smuggled(&f, "docs/guide.md", (9, 88));
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &format!("node {i}: span content kind"));
}

#[test]
fn a_clause_node_in_a_governance_file_that_is_not_markdown_is_graph_clause() {
    let f = clauses_fx();
    let (m, i) = smuggled(&f, "docs/adr/0104-data.txt", (0, 8));
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &format!("node {i}: span not Markdown"));
}

/// F2 of the review of M3.1: a file renamed from `.md` to `.txt` has the display
/// path `.txt`, which the stage never reads. A clause node on its old side, at
/// its old `.md` path, is forged: the check tests the display path of the file of
/// the span and not the path of the node.
#[test]
fn a_clause_node_on_the_old_side_of_a_file_renamed_to_txt_is_graph_clause() {
    let mut repo = RepoBuilder::new();
    repo.write("AGENTS.md", b"# Rules\n\nOne rule.\n");
    let note = |edit: &str| {
        format!(
            "# Notes\n\n{}{edit}\n",
            "A paragraph of the note.\n\n".repeat(20)
        )
    };
    repo.write("docs/adr/0200-x.md", note("Last one.").as_bytes());
    let base = repo.commit("base");
    repo.write("AGENTS.md", b"# Rules\n\nOne rule, edited.\n");
    repo.remove("docs/adr/0200-x.md");
    repo.write("docs/adr/0200-x.txt", note("Last one, edited.").as_bytes());
    let head = repo.commit("head");
    let f = fx(Scenario { repo, base, head });
    let (old, new) = ("docs/adr/0200-x.md", "docs/adr/0200-x.txt");
    let file = file_at(&f.m, new);
    assert_eq!(f.m.files[file].status, "renamed");
    assert!(
        f.m.nodes
            .iter()
            .all(|n| n.kind != NodeKind::Clause || n.path == "AGENTS.md"),
        "the honest model has no clause node in the renamed file"
    );
    f.passes(&f.m);
    // A clause node of the old side, with an edge from the hunk of the file.
    let mut m = f.m.clone();
    let h = hunk_of(&m, new).clone();
    let mut n = m.nodes[releases_or_first(&m)].clone();
    n.id = format!("{:064x}", 9);
    n.path = old.to_owned();
    n.path_bytes_hex = hex(old.as_bytes());
    n.state = DocState::Removed;
    let span = Span {
        file: h.file,
        side: SpanSide::Old,
        start: h.old_start,
        len: h.old_len,
    };
    let c = cf(&mut n);
    c.side = SpanSide::Old;
    c.span = span;
    (c.byte_start, c.byte_len) = (0, 8);
    m.edges.push(
        Edge::new(
            EdgeKind::InClause,
            h.id.clone(),
            n.id.clone(),
            Provenance::Deterministic,
            vec![span],
            1,
            None,
        )
        .expect("an edge"),
    );
    m.nodes.push(n);
    let m = sorted(m);
    let i = node_by_id(&m, &format!("{:064x}", 9));
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &format!("node {i}: span not Markdown"));
}

/// The first clause node of the model, to copy.
fn releases_or_first(m: &Model) -> usize {
    m.nodes
        .iter()
        .position(|n| n.kind == NodeKind::Clause)
        .expect("a clause node")
}

#[test]
fn a_clause_span_has_a_line_and_cannot_overflow() {
    let f = clauses_fx();
    node_refused(&f, releases(&f.m), |n| cf(n).span.len = 0, "span len");
    node_refused(
        &f,
        releases(&f.m),
        |n| {
            cf(n).span.start = usize::MAX;
            cf(n).span.len = 2;
        },
        "span range",
    );
}

// ---- graph_clause: the span against the text ----

#[test]
fn a_span_that_is_not_the_lines_of_its_bytes_is_graph_clause() {
    let f = clauses_fx();
    let what = "span is not the lines of its bytes";
    let span_of = |m: &Model, at: usize| m.nodes[at].clause.as_ref().expect("fields").span;
    // A span one line too long, past the end of the file, and one that starts a
    // line early and still meets its hunk.
    let last = last_item(&f.m);
    let mut long = span_of(&f.m, last);
    long.len = 2;
    let (m, i) = respan(&f.m, last, long);
    says(
        f.fails(&m, "graph_clause"),
        "graph_clause",
        &format!("node {i}: {what}"),
    );
    let at = row(&f.m);
    let mut early = span_of(&f.m, at);
    (early.start, early.len) = (11, 2);
    let (m, i) = respan(&f.m, at, early);
    says(
        f.fails(&m, "graph_clause"),
        "graph_clause",
        &format!("node {i}: {what}"),
    );
    // The bytes of another line under the same span.
    let at = releases(&f.m);
    node_refused(&f, at, |n| cf(n).byte_start = 0, what);
}

#[test]
fn the_bytes_of_a_clause_lie_inside_the_file() {
    let f = clauses_fx();
    node_refused(
        &f,
        releases(&f.m),
        |n| cf(n).byte_len += 100_000,
        "bytes past the file",
    );
    node_refused(
        &f,
        releases(&f.m),
        |n| cf(n).byte_start += 100_000,
        "bytes past the file",
    );
}

#[test]
fn a_shift_within_the_line_is_the_recompute_s_to_find() {
    // The same line, so the lines of the bytes are the span: the check cannot
    // tell, and the recompute can.
    let f = clauses_fx();
    let (m, _) = retouch_clause(&f.m, releases(&f.m), |n| cf(n).byte_start += 1);
    only_the_recompute_knows(&f, &m, "nodes");
}

// ---- graph_clause: ids ----

#[test]
fn a_clause_id_twice_is_graph_order_and_one_that_is_a_doc_id_is_graph_endpoint() {
    let f = clauses_fx();
    let mut m = f.m.clone();
    let dup = m.nodes[releases(&m)].clone();
    m.nodes.push(dup);
    m.nodes.sort();
    f.fails(&m, "graph_order");
    // A clause node that takes the id of a doc node: the edges that name the id
    // cannot name both.
    let doc =
        f.m.nodes
            .iter()
            .find(|n| n.kind == NodeKind::Doc)
            .expect("a doc");
    let (m, _) = retouch_clause(&f.m, releases(&f.m), |n| n.id = doc.id.clone());
    let got = message(f.independent(&m, &Options::default()));
    // The edge of the doc finds a clause node under its id: no node of two kinds
    // can be named by an edge, so the repeat across kinds is `graph_endpoint`'s.
    assert!(got.starts_with("graph_endpoint ("), "{got}");
}

#[test]
fn unsorted_clause_nodes_are_graph_order() {
    let f = clauses_fx();
    let mut m = f.m.clone();
    let n = m.nodes.len();
    m.nodes.swap(n - 1, n - 2);
    f.fails(&m, "graph_order");
}

// ---- the edges ----

#[test]
fn an_in_clause_edge_runs_from_a_hunk_to_a_clause_node() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let doc =
        f.m.nodes
            .iter()
            .find(|n| n.kind == NodeKind::Doc)
            .expect("a doc")
            .id
            .clone();
    let other = f.m.nodes[row(&f.m)].id.clone();
    // Another hunk than its own, which would be a self edge.
    let hunk = hunk_at(&f.m, 0);
    // From a node that is not a hunk, and to a hunk or a node that is not a clause.
    edge_refused(
        &f,
        at,
        |e| e.from = doc.clone(),
        "graph_endpoint",
        "edge {e}: from",
    );
    edge_refused(
        &f,
        at,
        |e| e.from = other.clone(),
        "graph_endpoint",
        "edge {e}: from",
    );
    edge_refused(
        &f,
        at,
        |e| e.from = "f".repeat(64),
        "graph_endpoint",
        "edge {e}: from",
    );
    edge_refused(
        &f,
        at,
        |e| e.to = hunk.clone(),
        "graph_endpoint",
        "edge {e}: to",
    );
    edge_refused(
        &f,
        at,
        |e| e.to = doc.clone(),
        "graph_endpoint",
        "edge {e}: to",
    );
    edge_refused(
        &f,
        at,
        |e| e.scope = Some(Scope::Directory),
        "graph_endpoint",
        "edge {e}: scope",
    );
}

#[test]
fn an_in_clause_edge_is_deterministic() {
    let f = clauses_fx();
    for p in [Provenance::Approximate, Provenance::Inferred] {
        edge_refused(
            &f,
            releases(&f.m),
            |e| e.provenance = p,
            "graph_provenance",
            "edge {e}",
        );
    }
}

#[test]
fn the_hunk_of_an_in_clause_edge_is_in_the_file_of_the_clause() {
    let f = clauses_fx();
    // Hunk 3 is in `docs/adr/0100-example.md`, hunk 0 is in `AGENTS.md`.
    let other = hunk_at(&f.m, 3);
    edge_refused(
        &f,
        releases(&f.m),
        |e| e.from = other.clone(),
        "graph_clause",
        "edge {e}: hunk is in another file",
    );
}

#[test]
fn the_range_of_the_hunk_meets_the_span_of_the_clause() {
    let f = clauses_fx();
    let miss = "edge {e}: hunk does not meet the clause";
    // A hunk of the same file, away from the clause: old lines 2 to 3.
    edge_refused(
        &f,
        row(&f.m),
        |e| e.from = hunk_at(&f.m, 0),
        "graph_clause",
        miss,
    );
    // On its own side: the new range of hunk 1 is empty, and the clause is on
    // the new side, in lines it does not hold.
    edge_refused(
        &f,
        releases(&f.m),
        |e| e.from = hunk_at(&f.m, 1),
        "graph_clause",
        miss,
    );
}

#[test]
fn a_hunk_with_no_lines_on_the_side_meets_nothing() {
    // Hunk 2 inserts at old line 17 and has no old lines. A span over old lines
    // 16 to 18 holds the point where it inserts, and a range test that did not
    // read the length as "no lines" would call that a meeting. The span is the
    // old side of `AGENTS.md`, which has 17 lines, so this checks the rule of
    // the edge and not the lines of the bytes: the rule of the node would also
    // refuse the span, so the node's refusal must not come first. It cannot: the
    // check of the node reads the edges before the text.
    let f = clauses_fx();
    let at = row(&f.m);
    let span = Span {
        file: 0,
        side: SpanSide::Old,
        start: 16,
        len: 3,
    };
    let (m, _) = respan(&f.m, at, span);
    let to = m.nodes[at].id.clone();
    let (m, e) = retouch_edge(&m, &to, |e| e.from = hunk_at(&f.m, 2));
    let got = message(f.independent(&m, &Options::default()));
    says(
        got,
        "graph_clause",
        &format!("edge {e}: hunk does not meet the clause"),
    );
}

#[test]
fn an_in_clause_edge_shows_the_one_span_of_its_clause_and_a_total_of_one() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let own = f.m.nodes[at].clause.as_ref().expect("fields").span;
    let shifted = Span {
        start: own.start + 1,
        ..own
    };
    let other_side = Span {
        side: SpanSide::Old,
        ..own
    };
    let other_file = Span { file: 1, ..own };
    let bad_edges: [(&str, EdgeChange); 7] = [
        ("two spans", Box::new(move |e| e.evidence = vec![own, own])),
        ("no span", Box::new(|e| e.evidence = Vec::new())),
        ("total 2", Box::new(|e| e.evidence_total = 2)),
        ("total 0", Box::new(|e| e.evidence_total = 0)),
        ("shifted", Box::new(move |e| e.evidence = vec![shifted])),
        (
            "other side",
            Box::new(move |e| e.evidence = vec![other_side]),
        ),
        (
            "other file",
            Box::new(move |e| e.evidence = vec![other_file]),
        ),
    ];
    for (name, change) in bad_edges {
        let to = f.m.nodes[at].id.clone();
        let (m, e) = retouch_edge(&f.m, &to, change);
        let got = f.fails(&m, "graph_clause");
        assert_eq!(got, format!("graph_clause (edge {e}: evidence)"), "{name}");
    }
}

#[test]
fn a_repeated_in_clause_edge_and_edges_out_of_order_are_graph_order() {
    let f = clauses_fx();
    let k = kind_at(&f.m, EdgeKind::InClause);
    let mut m = f.m.clone();
    let dup = m.edges[k].clone();
    m.edges.insert(k, dup);
    f.fails(&m, "graph_order");
    let mut m = f.m.clone();
    m.edges.swap(k, k + 1);
    f.fails(&m, "graph_order");
}

// ---- what the recompute alone catches ----

#[test]
fn a_forged_clause_id_fails_the_recompute() {
    let f = clauses_fx();
    let (m, _) = retouch_clause(&f.m, releases(&f.m), |n| n.id = format!("{:064x}", 9));
    only_the_recompute_knows(&f, &m, "nodes");
}

#[test]
fn a_forged_digest_kind_container_or_heading_that_fits_its_rules_fails_the_recompute() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let forgeries: [(&str, NodeChange); 5] = [
        ("digest", Box::new(|n| cf(n).text_digest = "0".repeat(64))),
        (
            "block kind",
            Box::new(|n| cf(n).block_kind = BlockKind::CodeBlock),
        ),
        (
            "containers",
            Box::new(|n| cf(n).containers = vec![Container::ListItem]),
        ),
        (
            "heading",
            Box::new(|n| {
                cf(n).heading_path[1] = "Releasez".to_owned();
                cf(n).heading_path_hex[1] = hex(b"Releasez");
            }),
        ),
        (
            "one heading fewer",
            Box::new(|n| {
                cf(n).heading_path.pop();
                cf(n).heading_path_hex.pop();
            }),
        ),
    ];
    for (name, change) in forgeries {
        let (m, _) = retouch_clause(&f.m, at, change);
        f.independent(&m, &Options::default())
            .unwrap_or_else(|e| panic!("{name}: independent_checks: {e}"));
        only_the_recompute_knows(&f, &m, "nodes");
    }
}

#[test]
fn a_clause_node_that_is_left_out_fails_the_recompute() {
    let f = clauses_fx();
    let at = row(&f.m);
    let id = f.m.nodes[at].id.clone();
    let mut m = f.m.clone();
    m.nodes.remove(at);
    m.edges
        .retain(|e| !(e.kind == EdgeKind::InClause && e.to == id));
    only_the_recompute_knows(&f, &m, "nodes");
}

#[test]
fn an_extra_clause_node_with_its_edge_fails_the_recompute() {
    let f = clauses_fx();
    let at = releases(&f.m);
    let one = f.m.nodes[at].clone();
    let mut m = f.m.clone();
    let id = format!("{:064x}", 5);
    m.nodes.push(Node {
        id: id.clone(),
        ..one
    });
    m.edges.push(
        Edge::new(
            EdgeKind::InClause,
            hunk_at(&m, 2),
            id,
            Provenance::Deterministic,
            vec![m.nodes[at].clause.as_ref().expect("fields").span],
            1,
            None,
        )
        .expect("an edge"),
    );
    let m = sorted(m);
    only_the_recompute_knows(&f, &m, "nodes");
}

#[test]
fn an_in_clause_edge_left_out_of_a_two_hunk_clause_fails_the_recompute() {
    let block = |a: &str, e: &str| {
        format!("# Notes\n\n```\n{a}\nline b\nline c\nline d\n{e}\n```\n").into_bytes()
    };
    let mut repo = RepoBuilder::new();
    repo.write("docs/adr/0500-block.md", &block("line a", "line e"));
    let base = repo.commit("base");
    repo.write("docs/adr/0500-block.md", &block("line A", "line E"));
    let head = repo.commit("head");
    let f = fx(Scenario { repo, base, head });
    // Drop one of the two edges of the code block: the model that is left is
    // well formed (the node keeps an edge) and not what the engine builds.
    // The code block is a pair (M3.2): it is `modified` on both sides, so the
    // head side is picked by its side.
    let at = clause_where(&f.m, "code block", |_, c| {
        c.block_kind == BlockKind::CodeBlock && c.span.side == SpanSide::New
    });
    let id = f.m.nodes[at].id.clone();
    let mut m = f.m.clone();
    let k = m
        .edges
        .iter()
        .position(|e| e.kind == EdgeKind::InClause && e.to == id)
        .expect("an edge");
    m.edges.remove(k);
    only_the_recompute_knows(&f, &m, "edges");
}

// ---- `clause_matches` edges, as far as the M3.2 stage needs (Task 53) ----
//
// The stopgap: the checks that exist for `in_clause` accept a clause node that
// is the end of a `clause_matches` edge, a `modified` state, and the new edge
// kind between two clause nodes. `graph_match` (Task 54) checks the rest of the
// edge. Each model here is `governance_clauses` with one pair forged in, so the
// tests do not depend on what the matcher finds: the model is made the same way
// whether or not the stage has paired the two paragraphs already.

use crate::model::graph::{ClauseMatch, ClauseRelation, ClauseVia};

/// The reworded paragraph of `AGENTS.md`: (old side, new side).
fn reworded(m: &Model) -> (usize, usize) {
    let side = |side: SpanSide| {
        clause_where(m, "reworded paragraph", |n, c| {
            n.path == "AGENTS.md"
                && c.block_kind == BlockKind::Paragraph
                && c.span.side == side
                && c.span.start == 2
        })
    };
    (side(SpanSide::Old), side(SpanSide::New))
}

fn a_match() -> ClauseMatch {
    ClauseMatch {
        via: ClauseVia::BlockSimilar,
        similarity_milli: 700,
        text_equal: false,
        relation: ClauseRelation::InPlace,
        ambiguous: false,
    }
}

/// The edge of the forged pair: from the head clause to the base clause.
fn pair_edge(m: &Model) -> Edge {
    let (old, new) = reworded(m);
    let span = |at: usize| m.nodes[at].clause.as_ref().expect("fields").span;
    Edge::new_match(
        m.nodes[new].id.clone(),
        m.nodes[old].id.clone(),
        Provenance::Approximate,
        vec![span(old), span(new)],
        a_match(),
    )
    .expect("a match edge")
}

/// The model with the two paragraphs `modified` and one `clause_matches` edge
/// between them (any edge of the kind between the two is replaced).
fn paired(m: &Model) -> Model {
    let (old, new) = reworded(m);
    let edge = pair_edge(m);
    let mut m = m.clone();
    m.nodes[old].state = DocState::Modified;
    m.nodes[new].state = DocState::Modified;
    // The stage may have paired the two already: that edge is replaced. The pairs
    // of other paragraphs stay.
    m.edges
        .retain(|e| !(e.kind == EdgeKind::ClauseMatches && e.from == edge.from && e.to == edge.to));
    m.edges.push(edge);
    sorted(m)
}

#[test]
fn a_clause_node_that_is_an_end_of_a_match_edge_and_is_modified_passes_the_model_checks() {
    let f = clauses_fx();
    let m = paired(&f.m);
    let pair = pair_edge(&m);
    assert_eq!(
        m.edges
            .iter()
            .filter(|e| e.kind == EdgeKind::ClauseMatches && e.from == pair.from)
            .count(),
        1,
        "the pair of the test, once"
    );
    f.independent(&m, &Options::default())
        .unwrap_or_else(|e| panic!("independent_checks: {e}"));
}

#[test]
fn a_partner_node_has_only_its_match_edge_and_passes() {
    let f = clauses_fx();
    let mut m = paired(&f.m);
    let (old, _) = reworded(&m);
    let id = m.nodes[old].id.clone();
    m.edges
        .retain(|e| !(e.kind == EdgeKind::InClause && e.to == id));
    f.independent(&m, &Options::default())
        .unwrap_or_else(|e| panic!("independent_checks: {e}"));
}

#[test]
fn a_clause_node_with_no_edge_of_either_kind_is_still_refused() {
    let f = clauses_fx();
    let mut m = paired(&f.m);
    let (old, new) = reworded(&m);
    let id = m.nodes[old].id.clone();
    // Both edges of the old paragraph go, and a spare keeps the counts level.
    // With no pair left the two paragraphs are unpaired again.
    m.edges.retain(|e| e.to != id);
    m.nodes[old].state = DocState::Removed;
    m.nodes[new].state = DocState::Added;
    let other = releases(&m);
    let spare = Edge::new(
        EdgeKind::InClause,
        hunk_at(&m, 0),
        m.nodes[other].id.clone(),
        Provenance::Deterministic,
        vec![m.nodes[other].clause.as_ref().expect("fields").span],
        1,
        None,
    )
    .expect("an edge");
    m.edges.push(spare);
    let m = sorted(m);
    let got = f.fails(&m, "graph_clause");
    says(
        got,
        "graph_clause",
        &format!("node {}: no edge", node_by_id(&m, &id)),
    );
}

#[test]
fn modified_is_the_state_of_an_end_of_a_match_edge_and_of_no_other_clause() {
    let f = clauses_fx();
    // `modified` with no match edge.
    let mut m = paired(&f.m);
    let pair = pair_edge(&m);
    m.edges
        .retain(|e| !(e.kind == EdgeKind::ClauseMatches && e.from == pair.from));
    let (_, new) = reworded(&m);
    let id = m.nodes[new].id.clone();
    let got = f.fails(&m, "graph_clause");
    says(
        got,
        "graph_clause",
        &format!("node {}: state", node_by_id(&m, &id)),
    );
    // An end of a match edge that is not `modified`, on either side.
    for (pick, state) in [
        (0, DocState::Added),
        (0, DocState::Removed),
        (1, DocState::Added),
        (1, DocState::Removed),
    ] {
        let mut m = paired(&f.m);
        let (old, new) = reworded(&m);
        let at = [old, new][pick];
        m.nodes[at].state = state;
        let id = m.nodes[at].id.clone();
        let m = sorted(m);
        let got = f.fails(&m, "graph_clause");
        // The state of the old side is `removed` and of the new side `added`
        // when no edge pairs it, so only the side's own value is not refused by
        // the rule of the side: the pair rule refuses it.
        says(
            got,
            "graph_clause",
            &format!("node {}: state", node_by_id(&m, &id)),
        );
    }
}

#[test]
fn a_match_edge_runs_between_two_clause_nodes() {
    let f = clauses_fx();
    let m = paired(&f.m);
    let pair = pair_edge(&m);
    let at = m
        .edges
        .iter()
        .position(|e| e.kind == EdgeKind::ClauseMatches && e.from == pair.from)
        .expect("the pair of the test");
    let hunk = hunk_at(&m, 0);
    let other_node = m
        .nodes
        .iter()
        .find(|n| n.kind != NodeKind::Clause)
        .map(|n| n.id.clone());
    type Change = Box<dyn Fn(&mut Edge)>;
    let mut ends: Vec<(&str, Change)> = vec![
        ("from", Box::new(|e| e.from = "f".repeat(64))),
        ("to", Box::new(|e| e.to = "f".repeat(64))),
        ("from", {
            let h = hunk.clone();
            Box::new(move |e| e.from = h.clone())
        }),
        ("to", {
            let h = hunk.clone();
            Box::new(move |e| e.to = h.clone())
        }),
    ];
    if let Some(id) = other_node {
        ends.push(("to", {
            let id = id.clone();
            Box::new(move |e| e.to = id.clone())
        }));
        ends.push(("from", Box::new(move |e| e.from = id.clone())));
    }
    for (what, change) in ends {
        let mut forged = m.clone();
        change(&mut forged.edges[at]);
        let key = (forged.edges[at].from.clone(), forged.edges[at].to.clone());
        let forged = sorted(forged);
        let i = forged
            .edges
            .iter()
            .position(|e| {
                e.kind == EdgeKind::ClauseMatches && (e.from.clone(), e.to.clone()) == key
            })
            .expect("the edge");
        let got = f.fails(&forged, "graph_endpoint");
        says(got, "graph_endpoint", &format!("edge {i}: {what}"));
    }
}

#[test]
fn a_matched_field_belongs_to_the_match_edge_alone() {
    let f = clauses_fx();
    let m = paired(&f.m);
    // Missing on a match edge.
    let mut forged = m.clone();
    let at = kind_at(&forged, EdgeKind::ClauseMatches);
    forged.edges[at].matched = None;
    let got = f.fails(&forged, "graph_endpoint");
    says(got, "graph_endpoint", &format!("edge {at}: matched"));
    // Present on an `in_clause` edge.
    let mut forged = m.clone();
    let at = kind_at(&forged, EdgeKind::InClause);
    forged.edges[at].matched = Some(a_match());
    let got = f.fails(&forged, "graph_endpoint");
    says(got, "graph_endpoint", &format!("edge {at}: matched"));
}

#[test]
fn the_in_clause_and_match_edges_share_one_cap_that_is_counted_before_any_edge_is_read() {
    let f = clauses_fx();
    let m = paired(&f.m);
    let mut forged = m.clone();
    let others = forged
        .edges
        .iter()
        .filter(|e| !matches!(e.kind, EdgeKind::InClause | EdgeKind::ClauseMatches))
        .count();
    let one = forged.edges[kind_at(&forged, EdgeKind::InClause)].clone();
    let two = forged.edges[kind_at(&forged, EdgeKind::ClauseMatches)].clone();
    // The same two edges over and over: a check that read an edge would find
    // the order or a bad end, not the count.
    forged
        .edges
        .retain(|e| !matches!(e.kind, EdgeKind::InClause | EdgeKind::ClauseMatches));
    forged
        .edges
        .extend((0..MAX_CLAUSE_EDGES).map(|_| one.clone()));
    forged.edges.push(two.clone());
    forged.edges.sort();
    assert_eq!(forged.edges.len(), others + MAX_CLAUSE_EDGES + 1);
    let got = f.fails(&forged, "graph_clause");
    says(
        got,
        "graph_clause",
        &format!(
            "{} in_clause and clause_matches edges, at most {MAX_CLAUSE_EDGES}",
            MAX_CLAUSE_EDGES + 1
        ),
    );
    // One fewer: the sum is no longer what refuses the model.
    let at = forged
        .edges
        .iter()
        .position(|e| e.kind == EdgeKind::InClause)
        .expect("an in_clause edge");
    forged.edges.remove(at);
    let got = message(f.independent(&forged, &Options::default()));
    assert!(!got.contains("in_clause and clause_matches"), "{got}");
}

// ---- `graph_match`: the `clause_matches` edges (M3.2 Task 54) ----
//
// The model is hostile. Each model here is an honest one with one rule forged,
// and the checks that read the model alone must say `graph_match` at that edge.
// A forged field is a value of the Rust type (the model has no JSON reader). The
// states of the clause nodes are settled after a forge (`settle`: `modified`
// exactly for an end of a match edge), so no test fails on the state rule of
// `graph_clause` by accident, and each message names the rule it is for. What the
// checks cannot know, a pair the matcher would not make, is the recompute's: the
// last tests show it refuses a pair that passes every rule here.

use std::collections::HashMap;

use super::graph_checks::{check_matches, match_steps, reset_match_steps};

/// Three governance files. `0200-pairs.md` (file 0) has three pairs in place:
/// two reworded paragraphs (`block_similar`, new lines 2 and 4) and one that was
/// only re-wrapped (`block_exact`, text equal, new line 6). A paragraph leaves
/// `0201-source.md` (file 1, old line 2) and the same text enters
/// `0202-target.md` (file 2, new line 4): the pair across two files. A hunk
/// meets both ends of each pair.
fn pairs_fx() -> Fx {
    let mut repo = RepoBuilder::new();
    repo.write(
        "docs/adr/0200-pairs.md",
        b"# Pairs\n\nThe owner reviews every change before it merges today.\n\nBuilders run the full gate before they open a request.\n\nTags are signed with the key\nof the owner at release.\n",
    );
    repo.write(
        "docs/adr/0201-source.md",
        b"# Source\n\nReleases are cut from main only after the gate passes.\n\nKeep this line.\n",
    );
    repo.write("docs/adr/0202-target.md", b"# Target\n\nKeep that line.\n");
    let base = repo.commit("base");
    repo.write(
        "docs/adr/0200-pairs.md",
        b"# Pairs\n\nThe owner reviews every change before it merges to main.\n\nBuilders run the full gate before they open a pull request.\n\nTags are signed with the key of the owner at release.\n",
    );
    repo.write("docs/adr/0201-source.md", b"# Source\n\nKeep this line.\n");
    repo.write(
        "docs/adr/0202-target.md",
        b"# Target\n\nKeep that line.\n\nReleases are cut from main only after the gate passes.\n",
    );
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

/// A heading that only changed its level: the matcher pairs the two headings by
/// `section_exact` with the texts unequal (the `#` marks are in the text).
fn heading_fx() -> Fx {
    let mut repo = RepoBuilder::new();
    repo.write(
        "docs/adr/0300-level.md",
        b"# Title\n\nSome rule text here stays.\n",
    );
    let base = repo.commit("base");
    repo.write(
        "docs/adr/0300-level.md",
        b"## Title\n\nSome rule text here stays.\n",
    );
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

/// The match edge whose head clause starts at new line `start` of `file`.
fn pair_at(m: &Model, file: usize, start: usize) -> usize {
    m.edges
        .iter()
        .position(|e| {
            e.kind == EdgeKind::ClauseMatches
                && e.evidence
                    .get(1)
                    .is_some_and(|s| s.file == file && s.start == start)
        })
        .unwrap_or_else(|| panic!("no pair at file {file}, line {start}"))
}

/// The first reworded paragraph (new line 2), the second (4), the re-wrapped one
/// (6) and the pair across two files.
fn sim_a(m: &Model) -> usize {
    pair_at(m, 0, 2)
}
fn sim_b(m: &Model) -> usize {
    pair_at(m, 0, 4)
}
fn rewrap(m: &Model) -> usize {
    pair_at(m, 0, 6)
}
fn across(m: &Model) -> usize {
    pair_at(m, 2, 4)
}

/// The nodes of a match edge: (head, base).
fn ends(m: &Model, at: usize) -> (usize, usize) {
    (
        node_by_id(m, &m.edges[at].from),
        node_by_id(m, &m.edges[at].to),
    )
}

fn edge_between(m: &Model, from: &str, to: &str) -> usize {
    m.edges
        .iter()
        .position(|e| e.kind == EdgeKind::ClauseMatches && e.from == from && e.to == to)
        .expect("the match edge")
}

fn span_of(m: &Model, node: usize) -> Span {
    m.nodes[node].clause.as_ref().expect("clause fields").span
}

/// The model with the state of each clause node settled (`modified` exactly for
/// an end of a match edge, else `removed` or `added` by its side), and sorted.
fn settle(mut m: Model) -> Model {
    let ends: std::collections::HashSet<String> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::ClauseMatches)
        .flat_map(|e| [e.from.clone(), e.to.clone()])
        .collect();
    for n in m.nodes.iter_mut().filter(|n| n.kind == NodeKind::Clause) {
        let side = n.clause.as_ref().expect("clause fields").side;
        n.state = match (ends.contains(&n.id), side) {
            (true, _) => DocState::Modified,
            (false, SpanSide::Old) => DocState::Removed,
            (false, SpanSide::New) => DocState::Added,
        };
    }
    sorted(m)
}

/// The model with match edge `at` changed and the states settled, and the index
/// of that edge in it.
fn forge_pair(m: &Model, at: usize, change: impl FnOnce(&mut Edge)) -> (Model, usize) {
    let mut m = m.clone();
    change(&mut m.edges[at]);
    let (from, to) = (m.edges[at].from.clone(), m.edges[at].to.clone());
    let m = settle(m);
    let i = edge_between(&m, &from, &to);
    (m, i)
}

/// The `matched` field of a match edge, for a change.
fn matched_of(e: &mut Edge) -> &mut ClauseMatch {
    e.matched.as_mut().expect("a matched field")
}

/// Asserts that `graph_match` refuses the model at edge `i` with `what`.
fn refused(f: &Fx, m: &Model, i: usize, what: &str) {
    let got = f.fails(m, "graph_match");
    says(got, "graph_match", &format!("edge {i}: {what}"));
}

/// Match edge `at`, changed, is refused by `graph_match` with `what`.
fn pair_refused(f: &Fx, at: usize, change: impl FnOnce(&mut Edge), what: &str) {
    let (m, i) = forge_pair(&f.m, at, change);
    refused(f, &m, i, what);
}

/// Match edge `at`, changed, passes every check that reads the model alone, and
/// the recompute refuses it in `part`.
fn pair_recomputed(f: &Fx, at: usize, change: impl FnOnce(&mut Edge), part: &str) {
    let (m, _) = forge_pair(&f.m, at, change);
    f.recompute_fails(&m, part);
}

const FILES: &str = "two files, and not an exact move";

#[test]
fn the_pairs_fixture_has_the_shapes_the_graph_match_tests_rely_on() {
    let f = pairs_fx();
    let m = &f.m;
    let want = |at: usize,
                via: ClauseVia,
                text_equal: bool,
                relation: ClauseRelation,
                prov: Provenance| {
        let e = &m.edges[at];
        let x = e.matched.expect("matched");
        assert_eq!(
            (x.via, x.text_equal, x.relation, e.provenance),
            (via, text_equal, relation, prov),
            "edge {at}"
        );
        assert_eq!(
            (x.similarity_milli == 1000, x.ambiguous),
            (text_equal, false)
        );
    };
    let (a, b, w, x) = (sim_a(m), sim_b(m), rewrap(m), across(m));
    want(
        a,
        ClauseVia::BlockSimilar,
        false,
        ClauseRelation::InPlace,
        Provenance::Approximate,
    );
    want(
        b,
        ClauseVia::BlockSimilar,
        false,
        ClauseRelation::InPlace,
        Provenance::Approximate,
    );
    want(
        w,
        ClauseVia::BlockExact,
        true,
        ClauseRelation::InPlace,
        Provenance::Deterministic,
    );
    want(
        x,
        ClauseVia::BlockExact,
        true,
        ClauseRelation::Moved,
        Provenance::Deterministic,
    );
    assert_eq!(
        m.edges
            .iter()
            .filter(|e| e.kind == EdgeKind::ClauseMatches)
            .count(),
        4
    );
    // The two ends of the pair across two files are in two files.
    let (h, bs) = ends(m, x);
    assert_ne!(span_of(m, h).file, span_of(m, bs).file);
    // The text of a pair that is equal has equal digests, of one that is not,
    // unequal ones.
    for (at, equal) in [(a, false), (b, false), (w, true), (x, true)] {
        let (h, bs) = ends(m, at);
        let digest = |n: usize| {
            m.nodes[n]
                .clause
                .as_ref()
                .expect("fields")
                .text_digest
                .clone()
        };
        assert_eq!(digest(h) == digest(bs), equal, "edge {at}");
    }
    // Every end has an `in_clause` edge: a hunk meets both ends of each pair.
    for at in [a, b, w, x] {
        let (h, bs) = ends(m, at);
        for n in [h, bs] {
            assert!(
                m.edges
                    .iter()
                    .any(|e| e.kind == EdgeKind::InClause && e.to == m.nodes[n].id),
                "edge {at}: node {n} has no hunk"
            );
        }
    }
    f.passes(m);
}

#[test]
fn a_heading_pair_of_section_exact_with_unequal_text_is_honest_and_passes() {
    let f = heading_fx();
    let at = kind_at(&f.m, EdgeKind::ClauseMatches);
    let x = f.m.edges[at].matched.expect("matched");
    assert_eq!(
        (x.via, x.text_equal, x.similarity_milli),
        (ClauseVia::SectionExact, false, 999)
    );
    let (h, b) = ends(&f.m, at);
    for n in [h, b] {
        assert_eq!(
            f.m.nodes[n].clause.as_ref().expect("fields").block_kind,
            BlockKind::Heading
        );
    }
    f.passes(&f.m);
}

// ---- counts first ----

#[test]
fn more_match_edges_than_half_the_clause_nodes_are_refused_before_any_edge_is_read() {
    let f = pairs_fx();
    let mut m = f.m.clone();
    let clauses = m
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Clause)
        .count();
    assert_eq!(clauses, 8);
    // A fifth edge, a copy of the first: each edge needs two clause nodes of its
    // own, so four is the most that eight nodes hold. A check that read an edge
    // would find the repeat (`graph_order`), not the count.
    let extra = m.edges[sim_a(&m)].clone();
    m.edges.push(extra);
    m.edges.sort();
    reset_match_steps();
    let got = f.fails(&m, "graph_match");
    says(
        got,
        "graph_match",
        "5 clause_matches edges for 8 clause nodes, at most half as many",
    );
    assert_eq!(match_steps(), 0, "no edge was read");
}

#[test]
fn fifty_thousand_match_edges_are_refused_by_their_count_and_no_edge_is_read() {
    let f = pairs_fx();
    let mut m = f.m.clone();
    let one = m.edges[sim_a(&m)].clone();
    // The most the shared cap allows: 50,000 edges of the two kinds in all.
    m.edges
        .retain(|e| !matches!(e.kind, EdgeKind::InClause | EdgeKind::ClauseMatches));
    m.edges.extend((0..MAX_CLAUSE_EDGES).map(|_| one.clone()));
    reset_match_steps();
    let got = message(f.independent(&m, &Options::default()));
    assert_eq!(
        got,
        format!(
            "graph_match ({MAX_CLAUSE_EDGES} clause_matches edges for 8 clause nodes, at most half as many)"
        )
    );
    assert_eq!(match_steps(), 0, "no edge was read");
}

/// `n` pairs of paragraphs, each end with an `in_clause` edge, in a model that is
/// not honest in any other way: only the edges and the nodes of the match check.
fn synthetic_pairs(f: &Fx, n: usize) -> Model {
    let mut m = f.m.clone();
    let at = sim_a(&m);
    let (h, b) = ends(&m, at);
    let (head, base) = (m.nodes[h].clone(), m.nodes[b].clone());
    let hunk = m.hunks[0].id.clone();
    m.nodes.clear();
    m.edges.clear();
    for k in 0..n {
        let ids = [format!("{:064x}", 2 * k + 1), format!("{:064x}", 2 * k + 2)];
        let mut nodes = [head.clone(), base.clone()];
        let mut spans = [span_of(&f.m, h), span_of(&f.m, b)];
        for (j, node) in nodes.iter_mut().enumerate() {
            node.id = ids[j].clone();
            node.state = DocState::Modified;
            spans[j].start = k;
            let c = cf(node);
            c.span = spans[j];
            c.text_digest = format!("{:064x}", 2 * k + 1 + j);
        }
        m.edges.push(
            Edge::new(
                EdgeKind::InClause,
                hunk.clone(),
                ids[0].clone(),
                Provenance::Deterministic,
                vec![spans[0]],
                1,
                None,
            )
            .expect("an edge"),
        );
        m.edges.push(
            Edge::new_match(
                ids[0].clone(),
                ids[1].clone(),
                Provenance::Approximate,
                vec![spans[1], spans[0]],
                a_match(),
            )
            .expect("a match edge"),
        );
        m.nodes.extend(nodes);
    }
    m
}

fn index_of(m: &Model) -> HashMap<&str, usize> {
    m.nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect()
}

#[test]
fn the_steps_of_the_match_check_are_counted_and_linear_in_the_edges() {
    let f = pairs_fx();
    // The most pairs the node cap holds: 10,000 pairs, 20,000 nodes and edges.
    let pairs = MAX_CLAUSE_NODES / 2;
    let m = synthetic_pairs(&f, pairs);
    assert_eq!(m.edges.len(), 2 * pairs);
    reset_match_steps();
    check_matches(&m, &index_of(&m)).unwrap_or_else(|e| panic!("check_matches: {e}"));
    // One step for each edge, to find the ends that a hunk meets, and one for
    // each match edge.
    assert_eq!(match_steps(), m.edges.len() + pairs);

    // A hostile model: every head clause paired with one base clause. The check
    // stops at the second edge and does not loop on.
    let mut hostile = m.clone();
    let base = hostile
        .edges
        .iter()
        .find(|e| e.kind == EdgeKind::ClauseMatches)
        .map(|e| (e.to.clone(), e.evidence[0]))
        .expect("a match edge");
    for e in hostile
        .edges
        .iter_mut()
        .filter(|e| e.kind == EdgeKind::ClauseMatches)
    {
        e.to = base.0.clone();
        e.evidence[0] = base.1;
    }
    reset_match_steps();
    let got = message(check_matches(&hostile, &index_of(&hostile)));
    assert!(got.starts_with("graph_match (edge "), "{got}");
    assert!(got.ends_with(": base clause in two matches)"), "{got}");
    assert_eq!(match_steps(), hostile.edges.len() + 2);
}

// ---- the ends ----

#[test]
fn a_match_edge_goes_from_a_head_clause() {
    let f = pairs_fx();
    // The ends swapped: the base clause is the `from`.
    pair_refused(
        &f,
        sim_a(&f.m),
        |e| std::mem::swap(&mut e.from, &mut e.to),
        "from is not a head clause",
    );
}

#[test]
fn a_match_edge_goes_to_a_base_clause() {
    let f = pairs_fx();
    let other = ends(&f.m, sim_b(&f.m)).0;
    let id = f.m.nodes[other].id.clone();
    // To the head clause of another pair.
    pair_refused(
        &f,
        sim_a(&f.m),
        |e| e.to = id.clone(),
        "to is not a base clause",
    );
}

#[test]
fn two_files_are_paired_only_by_the_exact_move() {
    let f = pairs_fx();
    let at = across(&f.m);
    // Each field of the exact pass forged: a pair of two files with any other
    // value is refused.
    type Change = Box<dyn Fn(&mut Edge)>;
    let changes: Vec<(&str, Change)> = vec![
        (
            "via label",
            Box::new(|e| matched_of(e).via = ClauseVia::Label),
        ),
        (
            "via section_exact",
            Box::new(|e| matched_of(e).via = ClauseVia::SectionExact),
        ),
        (
            "via block_similar",
            Box::new(|e| matched_of(e).via = ClauseVia::BlockSimilar),
        ),
        (
            "in place",
            Box::new(|e| matched_of(e).relation = ClauseRelation::InPlace),
        ),
        (
            "reordered",
            Box::new(|e| matched_of(e).relation = ClauseRelation::Reordered),
        ),
        (
            "text not equal",
            Box::new(|e| {
                matched_of(e).text_equal = false;
                matched_of(e).similarity_milli = 999;
                e.provenance = Provenance::Approximate;
            }),
        ),
        ("ambiguous", Box::new(|e| matched_of(e).ambiguous = true)),
    ];
    for (what, change) in changes {
        let (m, i) = forge_pair(&f.m, at, change);
        let got = f.fails(&m, "graph_match");
        assert_eq!(got, format!("graph_match (edge {i}: {FILES})"), "{what}");
    }
    // The kinds of the two ends differ (two kinds of the one text-like class).
    let (head, _) = ends(&f.m, at);
    let mut m = f.m.clone();
    cf(&mut m.nodes[head]).block_kind = BlockKind::HtmlBlock;
    let m = sorted(m);
    refused(&f, &m, at, FILES);
}

#[test]
fn a_pair_of_two_files_that_is_not_the_exact_pass_is_refused() {
    let f = pairs_fx();
    // The head clause of a pair of one file, and the base clause of the pair
    // across two files: the two texts differ and the score is the Dice of the
    // words.
    let (head, _) = ends(&f.m, sim_a(&f.m));
    let (_, base) = ends(&f.m, across(&f.m));
    let (h, b) = (f.m.nodes[head].id.clone(), f.m.nodes[base].id.clone());
    let mut m = f.m.clone();
    let spans = vec![span_of(&m, base), span_of(&m, head)];
    let at = sim_a(&m);
    m.edges[at] = Edge::new_match(
        h.clone(),
        b.clone(),
        Provenance::Approximate,
        spans,
        a_match(),
    )
    .expect("a match edge");
    let at = across(&m);
    m.edges.remove(at);
    let m = settle(m);
    let i = edge_between(&m, &h, &b);
    refused(&f, &m, i, FILES);
}

#[test]
fn an_exact_move_in_one_file_is_fine_and_the_recompute_says_if_it_happened() {
    let f = pairs_fx();
    // The matcher can say `block_exact` and `moved` of two clauses of one file.
    pair_recomputed(
        &f,
        rewrap(&f.m),
        |e| matched_of(e).relation = ClauseRelation::Moved,
        "edges",
    );
}

// ---- the fields ----

#[test]
fn a_score_above_1000_is_refused() {
    let f = pairs_fx();
    pair_refused(
        &f,
        sim_a(&f.m),
        |e| matched_of(e).similarity_milli = 1001,
        "similarity_milli above 1000",
    );
}

#[test]
fn a_score_of_1000_is_exactly_a_text_that_is_equal() {
    let f = pairs_fx();
    let what = "similarity_milli is 1000 exactly when text_equal";
    // Equal text, a score under 1000.
    pair_refused(
        &f,
        rewrap(&f.m),
        |e| matched_of(e).similarity_milli = 999,
        what,
    );
    // Unequal text, a score of 1000.
    pair_refused(
        &f,
        sim_a(&f.m),
        |e| matched_of(e).similarity_milli = 1000,
        what,
    );
}

#[test]
fn the_provenance_is_deterministic_exactly_when_the_text_is_equal() {
    let f = pairs_fx();
    let what = "provenance is deterministic exactly when text_equal";
    pair_refused(
        &f,
        rewrap(&f.m),
        |e| e.provenance = Provenance::Approximate,
        what,
    );
    pair_refused(
        &f,
        sim_a(&f.m),
        |e| e.provenance = Provenance::Deterministic,
        what,
    );
}

#[test]
fn text_equal_is_whether_the_two_text_digests_are_equal() {
    let f = pairs_fx();
    let what = "text_equal is not whether the text digests are equal";
    // Says equal, over two digests that differ: every other field agrees.
    pair_refused(
        &f,
        sim_a(&f.m),
        |e| {
            matched_of(e).text_equal = true;
            matched_of(e).similarity_milli = 1000;
            e.provenance = Provenance::Deterministic;
        },
        what,
    );
    // Says unequal, over two digests that are equal.
    pair_refused(
        &f,
        rewrap(&f.m),
        |e| {
            let x = matched_of(e);
            x.text_equal = false;
            x.similarity_milli = 999;
            x.via = ClauseVia::BlockSimilar;
            e.provenance = Provenance::Approximate;
        },
        what,
    );
    // A digest of an end changed in the node: the same.
    let at = rewrap(&f.m);
    let (head, _) = ends(&f.m, at);
    let mut m = f.m.clone();
    cf(&mut m.nodes[head]).text_digest = "f".repeat(64);
    refused(&f, &m, at, what);
}

#[test]
fn the_kinds_of_the_two_ends_must_be_ones_the_matcher_pairs() {
    let f = pairs_fx();
    let at = sim_a(&f.m);
    let (head, _) = ends(&f.m, at);
    for kind in [
        BlockKind::TableRow,
        BlockKind::Heading,
        BlockKind::FrontMatter,
    ] {
        let mut m = f.m.clone();
        cf(&mut m.nodes[head]).block_kind = kind;
        refused(&f, &m, at, "kinds do not pair");
    }
}

#[test]
fn the_text_like_kinds_pair_across_kinds() {
    let f = pairs_fx();
    let at = sim_a(&f.m);
    let (head, _) = ends(&f.m, at);
    for kind in [
        BlockKind::HtmlBlock,
        BlockKind::CodeBlock,
        BlockKind::LinkDefinition,
    ] {
        let mut m = f.m.clone();
        cf(&mut m.nodes[head]).block_kind = kind;
        // The model passes the checks that read it alone. The kind is the
        // recompute's to say.
        f.recompute_fails(&m, "nodes");
    }
}

#[test]
fn what_each_via_needs() {
    let f = pairs_fx();
    // `section_exact` of two texts that differ, and not a heading pair.
    pair_refused(
        &f,
        sim_a(&f.m),
        |e| matched_of(e).via = ClauseVia::SectionExact,
        "section_exact with unequal text, and not a heading pair",
    );
    // `block_exact` of two texts that differ.
    pair_refused(
        &f,
        sim_a(&f.m),
        |e| matched_of(e).via = ClauseVia::BlockExact,
        "block_exact with unequal text",
    );
    // `section_exact` of equal text is fine whatever the kind: the recompute
    // says whether the pass made it.
    pair_recomputed(
        &f,
        rewrap(&f.m),
        |e| matched_of(e).via = ClauseVia::SectionExact,
        "edges",
    );
    // `label` and `block_similar` take any score, equal text too.
    pair_recomputed(
        &f,
        rewrap(&f.m),
        |e| matched_of(e).via = ClauseVia::Label,
        "edges",
    );
    pair_recomputed(
        &f,
        rewrap(&f.m),
        |e| matched_of(e).via = ClauseVia::BlockSimilar,
        "edges",
    );
    pair_recomputed(
        &f,
        sim_a(&f.m),
        |e| matched_of(e).via = ClauseVia::Label,
        "edges",
    );
    pair_recomputed(
        &f,
        sim_a(&f.m),
        |e| matched_of(e).similarity_milli = 500,
        "edges",
    );
}

#[test]
fn a_heading_pair_of_unequal_text_is_section_exact_or_similar_and_not_block_exact() {
    let f = heading_fx();
    let at = kind_at(&f.m, EdgeKind::ClauseMatches);
    pair_refused(
        &f,
        at,
        |e| matched_of(e).via = ClauseVia::BlockExact,
        "block_exact with unequal text",
    );
    pair_recomputed(
        &f,
        at,
        |e| matched_of(e).via = ClauseVia::BlockSimilar,
        "edges",
    );
}

#[test]
fn ambiguous_is_for_a_block_exact_or_section_exact_pair_only() {
    let f = pairs_fx();
    let what = "ambiguous, and not block_exact or section_exact";
    pair_refused(&f, sim_a(&f.m), |e| matched_of(e).ambiguous = true, what);
    pair_refused(
        &f,
        rewrap(&f.m),
        |e| {
            matched_of(e).via = ClauseVia::Label;
            matched_of(e).ambiguous = true;
        },
        what,
    );
    // A `block_exact` pair may be ambiguous: the recompute says if it is.
    pair_recomputed(
        &f,
        rewrap(&f.m),
        |e| matched_of(e).ambiguous = true,
        "edges",
    );
    // So may a `section_exact` pair (F1).
    pair_recomputed(
        &f,
        rewrap(&f.m),
        |e| {
            matched_of(e).via = ClauseVia::SectionExact;
            matched_of(e).ambiguous = true;
        },
        "edges",
    );
}

#[test]
fn a_section_exact_pair_may_be_ambiguous_and_a_label_or_block_similar_pair_may_not() {
    // F1: the pass that pairs equal sections by order flags a pair too, so the
    // local rule lets `section_exact` carry `ambiguous`. The recompute says if
    // the pair is one the matcher makes.
    let f = pairs_fx();
    pair_recomputed(
        &f,
        rewrap(&f.m),
        |e| {
            matched_of(e).via = ClauseVia::SectionExact;
            matched_of(e).ambiguous = true;
        },
        "edges",
    );
    let what = "ambiguous, and not block_exact or section_exact";
    pair_refused(&f, sim_a(&f.m), |e| matched_of(e).ambiguous = true, what);
    for via in [ClauseVia::Label, ClauseVia::BlockSimilar] {
        pair_refused(
            &f,
            rewrap(&f.m),
            |e| {
                matched_of(e).via = via;
                matched_of(e).ambiguous = true;
            },
            what,
        );
    }
}

// ---- the evidence ----

#[test]
fn the_evidence_is_the_base_span_then_the_head_span_and_two_in_all() {
    let f = pairs_fx();
    let at = sim_a(&f.m);
    let (head, base) = ends(&f.m, at);
    let (h, b) = (span_of(&f.m, head), span_of(&f.m, base));
    pair_refused(&f, at, |e| e.evidence_total = 1, "evidence_total is not 2");
    pair_refused(&f, at, |e| e.evidence_total = 3, "evidence_total is not 2");
    let what = "evidence is not the base span and the head span";
    type Change = Box<dyn Fn(&mut Edge)>;
    let changes: Vec<(&str, Change)> = vec![
        ("swapped", Box::new(move |e| e.evidence = vec![h, b])),
        ("one span", Box::new(move |e| e.evidence = vec![b])),
        ("no span", Box::new(|e| e.evidence = vec![])),
        ("three spans", Box::new(move |e| e.evidence = vec![b, h, h])),
        (
            "head span moved",
            Box::new(move |e| {
                e.evidence = vec![
                    b,
                    Span {
                        start: h.start + 1,
                        ..h
                    },
                ]
            }),
        ),
        (
            "base span longer",
            Box::new(move |e| {
                e.evidence = vec![
                    Span {
                        len: b.len + 1,
                        ..b
                    },
                    h,
                ]
            }),
        ),
        (
            "base span in another file",
            Box::new(move |e| e.evidence = vec![Span { file: 1, ..b }, h]),
        ),
        (
            "head span of the other side",
            Box::new(move |e| {
                e.evidence = vec![
                    b,
                    Span {
                        side: SpanSide::Old,
                        ..h
                    },
                ]
            }),
        ),
    ];
    for (name, change) in changes {
        let (m, i) = forge_pair(&f.m, at, change);
        let got = f.fails(&m, "graph_match");
        assert_eq!(got, format!("graph_match (edge {i}: {what})"), "{name}");
    }
}

// ---- one match for each clause, and a hunk at one end ----

#[test]
fn a_head_clause_has_one_match_at_most() {
    let f = pairs_fx();
    // The pair of the second paragraph goes to the base clause of the first
    // pair's head: the head of the first pair is in two matches.
    let (a, b) = (sim_a(&f.m), sim_b(&f.m));
    let (head_a, base_a) = ends(&f.m, a);
    let (_, base_b) = ends(&f.m, b);
    let mut m = f.m.clone();
    // The second edge: from the head of A to the base of B.
    m.edges[b] = Edge::new_match(
        m.nodes[head_a].id.clone(),
        m.nodes[base_b].id.clone(),
        Provenance::Approximate,
        vec![span_of(&m, base_b), span_of(&m, head_a)],
        a_match(),
    )
    .expect("a match edge");
    let m = settle(m);
    let first = edge_between(&m, &m.nodes[head_a].id.clone(), &m.nodes[base_a].id.clone());
    let second = edge_between(&m, &m.nodes[head_a].id.clone(), &m.nodes[base_b].id.clone());
    refused(&f, &m, first.max(second), "head clause in two matches");
}

#[test]
fn a_base_clause_has_one_match_at_most() {
    let f = pairs_fx();
    let (a, b) = (sim_a(&f.m), sim_b(&f.m));
    let (_, base_a) = ends(&f.m, a);
    let (head_b, _) = ends(&f.m, b);
    let mut m = f.m.clone();
    // The second edge: from the head of B to the base of A.
    m.edges[b] = Edge::new_match(
        m.nodes[head_b].id.clone(),
        m.nodes[base_a].id.clone(),
        Provenance::Approximate,
        vec![span_of(&m, base_a), span_of(&m, head_b)],
        a_match(),
    )
    .expect("a match edge");
    let m = settle(m);
    let (head_a, _) = ends(&f.m, a);
    let first = edge_between(&m, &m.nodes[head_a].id.clone(), &m.nodes[base_a].id.clone());
    let second = edge_between(&m, &m.nodes[head_b].id.clone(), &m.nodes[base_a].id.clone());
    refused(&f, &m, first.max(second), "base clause in two matches");
}

#[test]
fn a_pair_needs_a_hunk_at_one_end_at_least() {
    let f = pairs_fx();
    let at = sim_a(&f.m);
    let (head, base) = ends(&f.m, at);
    let (h, b) = (f.m.nodes[head].id.clone(), f.m.nodes[base].id.clone());
    // One end without an `in_clause` edge is a partner node, and is fine.
    let mut one = f.m.clone();
    one.edges
        .retain(|e| !(e.kind == EdgeKind::InClause && e.to == b));
    f.independent(&one, &Options::default())
        .unwrap_or_else(|e| panic!("independent_checks: {e}"));
    // Neither end has one: the stage never makes such a pair.
    let mut none = one.clone();
    none.edges
        .retain(|e| !(e.kind == EdgeKind::InClause && e.to == h));
    let i = edge_between(&none, &h, &b);
    refused(&f, &none, i, "no hunk at either end");
}

// ---- the recompute ----

#[test]
fn two_pairs_with_their_bases_swapped_pass_every_rule_and_fail_the_recompute() {
    let f = pairs_fx();
    let (a, b) = (sim_a(&f.m), sim_b(&f.m));
    let ((head_a, base_a), (head_b, base_b)) = (ends(&f.m, a), ends(&f.m, b));
    let mut m = f.m.clone();
    for (at, head, base) in [(a, head_a, base_b), (b, head_b, base_a)] {
        let x = m.edges[at].matched.expect("matched");
        m.edges[at] = Edge::new_match(
            m.nodes[head].id.clone(),
            m.nodes[base].id.clone(),
            Provenance::Approximate,
            vec![span_of(&m, base), span_of(&m, head)],
            x,
        )
        .expect("a match edge");
    }
    let m = settle(m);
    f.recompute_fails(&m, "edges");
}

#[test]
fn a_model_without_one_honest_pair_fails_the_recompute() {
    let f = pairs_fx();
    for at in [sim_a(&f.m), rewrap(&f.m), across(&f.m)] {
        // The edge is gone and its two ends are `removed` and `added`: the model
        // is well formed, and not what the engine builds.
        let mut m = f.m.clone();
        m.edges.remove(at);
        let m = settle(m);
        f.recompute_fails(&m, "nodes");
        // The states left as they were: the model is not well formed.
        let mut m = f.m.clone();
        m.edges.remove(at);
        let got = f.fails(&sorted(m), "graph_clause");
        assert!(got.ends_with(": state)"), "{got}");
    }
}

#[test]
fn a_wrong_score_via_relation_or_flag_fails_the_recompute() {
    let f = pairs_fx();
    let a = sim_a(&f.m);
    pair_recomputed(&f, a, |e| matched_of(e).similarity_milli += 1, "edges");
    pair_recomputed(&f, a, |e| matched_of(e).via = ClauseVia::Label, "edges");
    pair_recomputed(
        &f,
        a,
        |e| matched_of(e).relation = ClauseRelation::Reordered,
        "edges",
    );
    pair_recomputed(
        &f,
        rewrap(&f.m),
        |e| matched_of(e).ambiguous = true,
        "edges",
    );
}

// ---- two survivors of the mutation table ----

#[test]
fn a_head_clause_that_no_hunk_meets_is_a_partner_too() {
    let f = pairs_fx();
    let (head, _) = ends(&f.m, sim_a(&f.m));
    let h = f.m.nodes[head].id.clone();
    let mut m = f.m.clone();
    m.edges
        .retain(|e| !(e.kind == EdgeKind::InClause && e.to == h));
    f.independent(&m, &Options::default())
        .unwrap_or_else(|e| panic!("independent_checks: {e}"));
}

#[test]
fn the_check_itself_refuses_an_edge_whose_end_or_field_is_missing() {
    let f = pairs_fx();
    let first = |m: &Model| {
        m.edges
            .iter()
            .position(|e| e.kind == EdgeKind::ClauseMatches)
            .expect("a match edge")
    };
    let say = |m: &Model| {
        let got = message(check_matches(m, &index_of(m)));
        assert_eq!(got, format!("graph_match (edge {}: ends)", first(m)));
    };
    let honest = synthetic_pairs(&f, 2);
    check_matches(&honest, &index_of(&honest)).expect("honest");
    let mut m = honest.clone();
    let at = first(&m);
    m.edges[at].to = "e".repeat(64);
    say(&m);
    let mut m = honest.clone();
    let at = first(&m);
    m.edges[at].from = "e".repeat(64);
    say(&m);
    let mut m = honest.clone();
    let at = first(&m);
    m.edges[at].matched = None;
    say(&m);
    // A node that is not a clause (or has no clause fields).
    let mut m = honest;
    let at = first(&m);
    let head = node_by_id(&m, &m.edges[at].from.clone());
    m.nodes[head].clause = None;
    say(&m);
}

// ---- `graph_wording`: the wording of clause nodes (M3.3 Task 58) ----
//
// The model is hostile. Each model here is an honest one (`wording_changes`) with
// one rule forged, and the checks must say `graph_wording` at that node. The
// structural rules read the model alone (`check_wording`, and the counts that
// `check_graph` reads before the byte sum); the rules about the bytes of the
// file (the text of a modal word, its case) read the blob (`check_wording_text`).
// What the checks cannot know, a class the rules would not give, a modal word
// that is not there, a wrong confidence, is the recompute's: the last tests show
// models that pass every rule here and fail it.

use super::graph_checks::{
    class_of, reset_wording_steps, reset_wording_text_cost, wording_steps, wording_text_cost,
};
use crate::model::graph::{Modal, Wording, WordingClass, WordingRule, WordingSignal};
use crate::model::lexicon::ENTRIES;

const NEW_SIDE: SpanSide = SpanSide::New;
const OLD_SIDE: SpanSide = SpanSide::Old;

fn wording_fx() -> Fx {
    fx(review_testkit::wording_changes())
}

/// The first clause node of `kind` on `side` in the file whose path ends with
/// `file`.
fn clause_in(m: &Model, file: &str, side: SpanSide, kind: BlockKind) -> usize {
    clause_where(m, file, |n, c| {
        n.path.ends_with(file) && c.side == side && c.block_kind == kind
    })
}

fn para(m: &Model, file: &str, side: SpanSide) -> usize {
    clause_in(m, file, side, BlockKind::Paragraph)
}

fn words(m: &mut Model, at: usize) -> &mut Wording {
    cf(&mut m.nodes[at]).wording.as_mut().expect("wording")
}

fn words_of(m: &Model, at: usize) -> &Wording {
    m.nodes[at]
        .clause
        .as_ref()
        .and_then(|c| c.wording.as_ref())
        .expect("wording")
}

/// The model with the wording of node `at` changed.
fn forged_wording(f: &Fx, at: usize, change: impl FnOnce(&mut Wording)) -> Model {
    let mut m = f.m.clone();
    change(words(&mut m, at));
    m
}

/// Asserts that `graph_wording` refuses the model at node `at` with `what`.
fn wording_says(f: &Fx, m: &Model, at: usize, what: &str) {
    let got = f.fails(m, "graph_wording");
    says(got, "graph_wording", &format!("node {at}: {what}"));
}

/// The wording of node `at`, changed, is refused with `what`.
fn wording_refused(f: &Fx, at: usize, change: impl FnOnce(&mut Wording), what: &str) {
    let m = forged_wording(f, at, change);
    wording_says(f, &m, at, what);
}

/// The wording of node `at`, changed, passes every check that reads the model
/// alone and the check of the bytes, and the recompute refuses it in `part`.
fn wording_recomputed(f: &Fx, at: usize, change: impl FnOnce(&mut Wording), part: &str) {
    f.recompute_fails(&forged_wording(f, at, change), part);
}

/// `check_wording` on a model, which reads nothing but the model.
fn structural(m: &Model) -> Result<(), Error> {
    super::graph_checks::check_wording(m, &index_of(m))
}

/// `n` modal words of one byte each, in the range of the clause, two bytes apart.
fn spread(c: &ClauseFields, n: usize) -> Vec<Modal> {
    (0..n)
        .map(|k| Modal {
            start: c.byte_start + 2 * k,
            len: 1,
            entry: "lc.must".to_owned(),
            confidence_milli: 600,
        })
        .collect()
}

fn a_signal(rule: WordingRule, side: SpanSide, start: usize, len: usize) -> WordingSignal {
    WordingSignal {
        rule,
        side,
        start,
        len,
    }
}

/// The paragraphs the tests below forge. Each name is the file, then `_new` or
/// `_old`.
struct Nodes {
    weak_new: usize,
    weak_old: usize,
    strong_new: usize,
    both_new: usize,
    rev_new: usize,
    cond_new: usize,
    quant_new: usize,
    ref_new: usize,
    added_new: usize,
    removed_old: usize,
    code_new: usize,
    move_from_old: usize,
    move_to_new: usize,
    wrapped_new: usize,
}

fn nodes_of(m: &Model) -> Nodes {
    Nodes {
        weak_new: para(m, "0500-weakened.md", NEW_SIDE),
        weak_old: para(m, "0500-weakened.md", OLD_SIDE),
        strong_new: para(m, "0501-strengthened.md", NEW_SIDE),
        both_new: para(m, "0516-both.md", NEW_SIDE),
        rev_new: para(m, "0502-reversed.md", NEW_SIDE),
        cond_new: para(m, "0505-condition.md", NEW_SIDE),
        quant_new: para(m, "0506-quantifier.md", NEW_SIDE),
        ref_new: para(m, "0517-reference.md", NEW_SIDE),
        added_new: para(m, "0503-added-rule.md", NEW_SIDE),
        removed_old: para(m, "0504-removed-rule.md", OLD_SIDE),
        code_new: clause_in(m, "0515-code.md", NEW_SIDE, BlockKind::CodeBlock),
        move_from_old: para(m, "0513-from.md", OLD_SIDE),
        move_to_new: para(m, "0514-to.md", NEW_SIDE),
        wrapped_new: para(m, "0507-wrapped.md", NEW_SIDE),
    }
}

#[test]
fn the_wording_fixture_has_the_shapes_the_graph_wording_tests_rely_on() {
    use WordingClass as C;
    use WordingRule as R;
    let f = wording_fx();
    let (m, n) = (&f.m, nodes_of(&f.m));
    let shape = |at: usize| {
        let w = words_of(m, at);
        (
            w.classes.clone(),
            w.rules.clone(),
            w.modals.len(),
            w.signals.len(),
        )
    };
    assert_eq!(shape(n.weak_new), (vec![C::Weakened], vec![R::Down], 1, 0));
    assert_eq!(shape(n.weak_old), (vec![], vec![], 1, 0));
    assert_eq!(
        shape(n.strong_new),
        (vec![C::Strengthened], vec![R::Up], 1, 0)
    );
    assert_eq!(
        shape(n.both_new),
        (
            vec![C::Strengthened, C::Weakened],
            vec![R::Up, R::Down],
            2,
            0
        )
    );
    assert_eq!(shape(n.rev_new), (vec![C::Reversed], vec![R::Flip], 1, 0));
    assert_eq!(
        shape(n.cond_new),
        (vec![C::Rescoped], vec![R::ScopeCondition], 1, 1)
    );
    assert_eq!(
        shape(n.quant_new),
        (vec![C::Rescoped], vec![R::ScopeQuantifier], 1, 2)
    );
    assert_eq!(
        shape(n.ref_new),
        (vec![C::Rescoped], vec![R::ScopeReference], 1, 1)
    );
    assert_eq!(shape(n.added_new), (vec![C::Added], vec![R::Add], 1, 0));
    assert_eq!(
        shape(n.removed_old),
        (vec![C::Removed], vec![R::Remove], 1, 0)
    );
    // The ends of the pair across two files and of a re-wrap hold their modal
    // words and no class.
    for at in [n.move_from_old, n.move_to_new, n.wrapped_new] {
        assert_eq!(shape(at), (vec![], vec![], 1, 0), "node {at}");
    }
    // A code block has no wording.
    assert!(
        m.nodes[n.code_new]
            .clause
            .as_ref()
            .unwrap()
            .wording
            .is_none()
    );
    // The unpaired nodes are `added` and `removed`, the pair ends `modified`.
    assert_eq!(m.nodes[n.added_new].state, DocState::Added);
    assert_eq!(m.nodes[n.removed_old].state, DocState::Removed);
    assert_eq!(m.nodes[n.weak_new].state, DocState::Modified);
    f.passes(m);
}

#[test]
fn an_honest_model_passes_graph_wording_alone_and_with_the_bytes() {
    let f = wording_fx();
    structural(&f.m).unwrap_or_else(|e| panic!("check_wording: {e}"));
    f.passes(&f.m);
}

#[test]
fn a_model_with_no_wording_passes_and_costs_no_step() {
    let f = clauses_fx();
    reset_wording_steps();
    structural(&f.m).expect("no wording");
    assert_eq!(wording_steps(), 0);
}

// ---- counts first ----

#[test]
fn more_modals_signals_classes_or_rules_than_the_engine_makes_are_refused_by_their_count() {
    let f = wording_fx();
    let n = nodes_of(&f.m);
    let at = n.both_new;
    let modal = words_of(&f.m, at).modals[0].clone();
    let signal = a_signal(WordingRule::ScopeCondition, NEW_SIDE, 0, 1);
    let rule_total = WordingRule::ALL.len();
    let class_total = WordingClass::ALL.len();
    assert_eq!((class_total, rule_total), (6, 12));
    wording_refused(
        &f,
        at,
        |w| w.modals = vec![modal.clone(); 17],
        "17 modals, at most 16",
    );
    wording_refused(
        &f,
        at,
        |w| w.signals = vec![signal.clone(); 17],
        "17 signals, at most 16",
    );
    wording_refused(
        &f,
        at,
        |w| w.classes = vec![WordingClass::Added; 7],
        "7 classes, at most 6",
    );
    wording_refused(
        &f,
        at,
        |w| w.rules = vec![WordingRule::Add; 13],
        "13 rules, at most 12",
    );
}

#[test]
fn the_most_the_engine_makes_is_not_refused_by_a_count() {
    let f = wording_fx();
    let at = nodes_of(&f.m).both_new;
    let modal = words_of(&f.m, at).modals[0].clone();
    let m = forged_wording(&f, at, |w| {
        w.modals = vec![modal.clone(); 16];
        w.signals = vec![a_signal(WordingRule::ScopeCondition, NEW_SIDE, 0, 1); 16];
        w.classes = vec![WordingClass::Added; 6];
        w.rules = vec![WordingRule::Add; 12];
    });
    let got = message(f.independent(&m, &Options::default()));
    assert!(!got.contains("at most"), "{got}");
}

#[test]
fn a_hostile_node_of_100000_modals_is_refused_by_the_count_before_any_loop() {
    let f = wording_fx();
    let at = nodes_of(&f.m).both_new;
    let modal = words_of(&f.m, at).modals[0].clone();
    let m = forged_wording(&f, at, |w| w.modals = vec![modal.clone(); 100_000]);
    // The model is over the byte budget too: the count is read first.
    assert!(
        m.nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Clause)
            .map(node_bytes)
            .sum::<usize>()
            > MAX_CLAUSE_BYTES
    );
    reset_wording_steps();
    let got = f.fails(&m, "graph_wording");
    says(
        got,
        "graph_wording",
        &format!("node {at}: 100000 modals, at most 16"),
    );
    assert_eq!(wording_steps(), 0, "no modal was read");
}

#[test]
fn the_wording_of_other_nodes_than_the_first_is_counted_too() {
    // The count is read for every clause node before any is decoded.
    let f = wording_fx();
    let m0 = nodes_of(&f.m);
    let last =
        f.m.nodes
            .iter()
            .rposition(|n| n.clause.as_ref().is_some_and(|c| c.wording.is_some()))
            .expect("a node with wording");
    assert!(last > 0);
    let modal = words_of(&f.m, m0.both_new).modals[0].clone();
    wording_refused(
        &f,
        last,
        |w| w.modals = vec![modal.clone(); 17],
        "17 modals, at most 16",
    );
}

// ---- the node: its kind and that it holds something ----

#[test]
fn wording_on_a_block_kind_that_is_not_prose_is_refused() {
    let f = wording_fx();
    let n = nodes_of(&f.m);
    let wording = words_of(&f.m, n.added_new).clone();
    for kind in BlockKind::ALL {
        let mut m = f.m.clone();
        cf(&mut m.nodes[n.added_new]).block_kind = *kind;
        let prose = matches!(
            kind,
            BlockKind::Heading | BlockKind::Paragraph | BlockKind::TableRow
        );
        if prose {
            structural(&m).unwrap_or_else(|e| panic!("{kind:?}: {e}"));
        } else {
            wording_says(&f, &m, n.added_new, "block kind");
        }
    }
    // The code block of the fixture, with the wording of a paragraph.
    let mut m = f.m.clone();
    cf(&mut m.nodes[n.code_new]).wording = Some(wording);
    wording_says(&f, &m, n.code_new, "block kind");
}

#[test]
fn a_wording_with_no_modal_and_no_class_is_refused() {
    let f = wording_fx();
    let n = nodes_of(&f.m);
    // `weak_old` holds one modal and no class: take the modal away.
    wording_refused(
        &f,
        n.weak_old,
        |w| w.modals.clear(),
        "no modals and no classes",
    );
    // With a class and no modal it is the wording of a head clause that lost its
    // modal words (`remove`), which is honest.
    let mut m = f.m.clone();
    let w = words(&mut m, n.weak_new);
    (w.classes, w.rules) = (vec![WordingClass::Removed], vec![WordingRule::Remove]);
    w.modals.clear();
    structural(&m).expect("a class and no modal");
}

// ---- the modal words ----

#[test]
fn a_modal_range_that_is_empty_or_leaves_its_clause_is_refused() {
    let f = wording_fx();
    let n = nodes_of(&f.m);
    let at = n.weak_new;
    let c = f.m.nodes[at].clause.as_ref().unwrap();
    let (start, end) = (c.byte_start, c.byte_start + c.byte_len);
    let change = |s: usize, l: usize| {
        move |w: &mut Wording| {
            w.modals[0].start = s;
            w.modals[0].len = l;
        }
    };
    let what = "modal 0: range";
    wording_refused(&f, at, change(start + 2, 0), what);
    wording_refused(&f, at, change(start - 1, 6), what);
    wording_refused(&f, at, change(end - 2, 6), what);
    wording_refused(&f, at, change(end, 1), what);
    wording_refused(&f, at, change(usize::MAX, 6), what);
    wording_refused(&f, at, change(usize::MAX - 2, 6), what);
    wording_refused(&f, at, change(start, usize::MAX), what);
    // The first and the last byte of the clause are inside.
    let mut m = f.m.clone();
    words(&mut m, at).modals[0].start = start;
    words(&mut m, at).modals[0].len = 1;
    structural(&m).expect("the first byte");
    words(&mut m, at).modals[0].start = end - 1;
    structural(&m).expect("the last byte");
    words(&mut m, at).modals[0].start = start;
    words(&mut m, at).modals[0].len = end - start;
    structural(&m).expect("the whole clause");
}

#[test]
fn a_modal_range_that_wraps_at_the_end_of_the_address_space_is_refused() {
    // A clause that ends at `usize::MAX` (the stage never makes one) and a modal
    // whose end wraps: `start + len` must be checked, not saturated.
    let f = wording_fx();
    let at = nodes_of(&f.m).weak_new;
    let mut m = f.m.clone();
    let c = cf(&mut m.nodes[at]);
    c.byte_start = usize::MAX - 10;
    c.byte_len = 10;
    let w = c.wording.as_mut().expect("wording");
    w.modals[0].start = usize::MAX - 2;
    w.modals[0].len = 6;
    let got = message(structural(&m));
    assert_eq!(got, format!("graph_wording (node {at}: modal 0: range)"));
    // The same range with a length that does not wrap is inside.
    let c = cf(&mut m.nodes[at]);
    c.wording.as_mut().expect("wording").modals[0].len = 2;
    structural(&m).expect("a range that ends at the end of the clause");
}

#[test]
fn modal_words_are_in_byte_order_and_do_not_overlap() {
    let f = wording_fx();
    let at = nodes_of(&f.m).both_new;
    let what = "modal 1: not after the one before";
    // Out of order.
    wording_refused(&f, at, |w| w.modals.reverse(), what);
    // Equal, and overlapping by one byte.
    wording_refused(
        &f,
        at,
        |w| {
            w.modals[1] = Modal {
                ..w.modals[0].clone()
            }
        },
        what,
    );
    wording_refused(
        &f,
        at,
        |w| w.modals[1].start = w.modals[0].start + w.modals[0].len - 1,
        what,
    );
    // Next to each other is not overlapping.
    let mut m = f.m.clone();
    let first = words(&mut m, at).modals[0].clone();
    words(&mut m, at).modals[1].start = first.start + first.len;
    structural(&m).expect("adjacent words");
}

#[test]
fn a_modal_entry_that_is_not_in_the_table_is_refused() {
    let f = wording_fx();
    let at = nodes_of(&f.m).weak_new;
    for entry in [
        "",
        "lc.maybe",
        "EXT.SHOULD",
        "ext.should ",
        "caps.must.",
        "x",
    ] {
        wording_refused(
            &f,
            at,
            |w| w.modals[0].entry = entry.to_owned(),
            "modal 0: entry",
        );
    }
}

#[test]
fn a_modal_confidence_that_its_entry_does_not_allow_is_refused() {
    let f = wording_fx();
    let at = nodes_of(&f.m).weak_new;
    // `ext.should` has one value, 500.
    for confidence in [0, 499, 501, 600, 1000, u16::MAX] {
        wording_refused(
            &f,
            at,
            |w| w.modals[0].confidence_milli = confidence,
            "modal 0: confidence",
        );
    }
    // Every entry of the table allows its own two values and no other: a value
    // of another entry is refused.
    for e in ENTRIES {
        for ok in [e.confidence_milli, e.caps_confidence_milli] {
            let m = forged_wording(&f, at, |w| {
                w.modals[0].entry = e.id.to_owned();
                w.modals[0].confidence_milli = ok;
            });
            structural(&m).unwrap_or_else(|err| panic!("{} {ok}: {err}", e.id));
        }
        let other = (0..=1000u16)
            .find(|v| *v != e.confidence_milli && *v != e.caps_confidence_milli)
            .expect("a value");
        let m = forged_wording(&f, at, |w| {
            w.modals[0].entry = e.id.to_owned();
            w.modals[0].confidence_milli = other;
        });
        let got = message(structural(&m));
        assert_eq!(
            got,
            format!("graph_wording (node {at}: modal 0: confidence)")
        );
    }
}

#[test]
fn modals_cut_is_true_only_with_exactly_16_modals() {
    let f = wording_fx();
    let at = nodes_of(&f.m).both_new;
    let c = f.m.nodes[at].clause.clone().unwrap();
    let what = "modals_cut";
    for n in [0usize, 1, 2, 15] {
        wording_refused(
            &f,
            at,
            |w| {
                w.modals = spread(&c, n);
                w.modals_cut = Some(true);
            },
            what,
        );
    }
    // `false` is never written.
    for n in [0usize, 15, 16] {
        wording_refused(
            &f,
            at,
            |w| {
                w.modals = spread(&c, n);
                w.modals_cut = Some(false);
            },
            what,
        );
    }
    // 16 modals, with the flag or without it, pass the model alone.
    for cut in [Some(true), None] {
        let m = forged_wording(&f, at, |w| {
            w.modals = spread(&c, 16);
            w.modals_cut = cut;
        });
        structural(&m).unwrap_or_else(|e| panic!("{cut:?}: {e}"));
    }
}

// ---- the classes and the rules ----

#[test]
fn classes_are_sorted_by_rank_without_repeats() {
    use WordingClass as C;
    let f = wording_fx();
    let at = nodes_of(&f.m).both_new;
    let what = "classes not sorted";
    // The same set of classes as the rules give, in the wrong order or twice.
    wording_refused(
        &f,
        at,
        |w| w.classes = vec![C::Weakened, C::Strengthened],
        what,
    );
    wording_refused(
        &f,
        at,
        |w| w.classes = vec![C::Strengthened, C::Strengthened, C::Weakened],
        what,
    );
    wording_refused(
        &f,
        at,
        |w| w.classes = vec![C::Strengthened, C::Weakened, C::Weakened],
        what,
    );
    // Sorted and without repeats is the honest list.
    structural(&f.m).expect("honest");
}

#[test]
fn rules_are_sorted_by_rank_without_repeats() {
    use WordingRule as R;
    let f = wording_fx();
    let at = nodes_of(&f.m).both_new;
    let what = "rules not sorted";
    wording_refused(&f, at, |w| w.rules = vec![R::Down, R::Up], what);
    wording_refused(&f, at, |w| w.rules = vec![R::Up, R::Up, R::Down], what);
    wording_refused(&f, at, |w| w.rules = vec![R::Up, R::Down, R::Down], what);
}

#[test]
fn the_classes_are_the_classes_of_the_rules() {
    use WordingClass as C;
    use WordingRule as R;
    let f = wording_fx();
    let at = nodes_of(&f.m).both_new;
    let what = "classes are not the classes of the rules";
    wording_refused(&f, at, |w| w.classes = vec![C::Strengthened], what);
    wording_refused(&f, at, |w| w.classes = vec![C::Weakened], what);
    wording_refused(
        &f,
        at,
        |w| w.classes = vec![C::Strengthened, C::Weakened, C::Reversed],
        what,
    );
    wording_refused(&f, at, |w| w.rules = vec![R::Up], what);
    wording_refused(&f, at, |w| w.rules = vec![R::Down], what);
    wording_refused(&f, at, |w| w.rules = vec![R::Up, R::Down, R::Flip], what);
    wording_refused(&f, at, |w| w.rules = vec![R::Up, R::Flip], what);
    wording_refused(&f, at, |w| w.classes = vec![], what);
    wording_refused(&f, at, |w| w.rules = vec![], what);
    // Two rules of one class give that class: honest.
    let mut m = f.m.clone();
    let w = words(&mut m, at);
    (w.classes, w.rules) = (vec![C::Strengthened], vec![R::Up, R::UpMax]);
    structural(&m).expect("two rules, one class");
}

#[test]
fn the_class_of_each_rule_is_the_one_the_engine_gives() {
    use crate::model::wording::Rule;
    let rules = [
        Rule::Add,
        Rule::Remove,
        Rule::Up,
        Rule::Down,
        Rule::UpMax,
        Rule::DownMax,
        Rule::AddModal,
        Rule::RemoveModal,
        Rule::Flip,
        Rule::ScopeCondition,
        Rule::ScopeQuantifier,
        Rule::ScopeReference,
    ];
    assert_eq!(rules.len(), WordingRule::ALL.len());
    for (rule, wire) in rules.into_iter().zip(WordingRule::ALL) {
        assert_eq!(WordingRule::from(rule), *wire);
        assert_eq!(
            class_of(*wire),
            WordingClass::from(rule.class()),
            "{wire:?}"
        );
    }
}

#[test]
fn the_confidence_is_present_exactly_when_there_is_a_class_and_is_at_most_1000() {
    let f = wording_fx();
    let n = nodes_of(&f.m);
    let what = "confidence_milli";
    // A class and no confidence.
    wording_refused(&f, n.weak_new, |w| w.confidence_milli = None, what);
    // A confidence and no class: a base end holds modals only.
    wording_refused(&f, n.weak_old, |w| w.confidence_milli = Some(600), what);
    // Above 1000.
    wording_refused(&f, n.weak_new, |w| w.confidence_milli = Some(1001), what);
    wording_refused(
        &f,
        n.weak_new,
        |w| w.confidence_milli = Some(u16::MAX),
        what,
    );
    // Exactly 1000 is a value.
    let m = forged_wording(&f, n.weak_new, |w| w.confidence_milli = Some(1000));
    structural(&m).expect("1000");
    f.independent(&m, &Options::default())
        .unwrap_or_else(|e| panic!("independent_checks: {e}"));
}

// ---- the signals ----

#[test]
fn signals_are_for_the_class_rescoped_alone() {
    use WordingClass as C;
    use WordingRule as R;
    let f = wording_fx();
    let n = nodes_of(&f.m);
    let what = "signals, and the classes are not exactly rescoped";
    // Another class, no class, and `rescoped` among others.
    let c = f.m.nodes[n.weak_new].clause.clone().unwrap();
    let inside = c.byte_start + 2;
    let signal_inside = || vec![a_signal(R::ScopeCondition, NEW_SIDE, inside, 1)];
    wording_refused(&f, n.weak_new, |w| w.signals = signal_inside(), what);
    wording_refused(&f, n.weak_old, |w| w.signals = signal_inside(), what);
    let c = f.m.nodes[n.cond_new].clause.clone().unwrap();
    let inside = c.byte_start + 2;
    wording_refused(
        &f,
        n.cond_new,
        |w| {
            w.classes = vec![C::Rescoped, C::Reversed];
            w.rules = vec![R::Flip, R::ScopeCondition];
            w.signals = vec![a_signal(R::ScopeCondition, NEW_SIDE, inside, 1)];
        },
        what,
    );
    wording_refused(
        &f,
        n.cond_new,
        |w| {
            w.classes = vec![C::Added, C::Rescoped];
            w.rules = vec![R::Add, R::ScopeCondition];
            w.signals = vec![a_signal(R::ScopeCondition, NEW_SIDE, inside, 1)];
        },
        what,
    );
    // With no class and no signal, nothing is wrong: honest.
    structural(&f.m).expect("honest");
}

#[test]
fn a_signal_is_for_a_scope_rule() {
    use WordingRule as R;
    let f = wording_fx();
    let at = nodes_of(&f.m).cond_new;
    for rule in WordingRule::ALL {
        let scope = matches!(
            rule,
            R::ScopeCondition | R::ScopeQuantifier | R::ScopeReference
        );
        let m = forged_wording(&f, at, |w| w.signals[0].rule = *rule);
        if scope {
            structural(&m).unwrap_or_else(|e| panic!("{rule:?}: {e}"));
        } else {
            wording_says(&f, &m, at, "signal 0: rule");
        }
    }
}

#[test]
fn a_signal_of_the_head_is_in_the_head_clause_and_a_signal_of_the_base_in_the_base_clause() {
    use WordingRule as R;
    let f = wording_fx();
    let n = nodes_of(&f.m);
    let what = "signal 0: range";
    // The head clause of `0505-condition.md`: [18, 59). Its base clause: [18, 46).
    let head = f.m.nodes[n.cond_new].clause.clone().unwrap();
    let (hs, he) = (head.byte_start, head.byte_start + head.byte_len);
    let sig = |side: SpanSide, start: usize, len: usize| {
        move |w: &mut Wording| w.signals[0] = a_signal(R::ScopeCondition, side, start, len)
    };
    wording_refused(&f, n.cond_new, sig(NEW_SIDE, hs - 1, 2), what);
    wording_refused(&f, n.cond_new, sig(NEW_SIDE, he - 1, 2), what);
    wording_refused(&f, n.cond_new, sig(NEW_SIDE, hs + 2, 0), what);
    wording_refused(&f, n.cond_new, sig(NEW_SIDE, usize::MAX, 2), what);
    wording_refused(&f, n.cond_new, sig(NEW_SIDE, hs, usize::MAX), what);
    // On the old side the range is the base clause's: past its end, though inside
    // the head clause.
    let base =
        f.m.nodes
            .iter()
            .find_map(|x| {
                let c = x.clause.as_ref()?;
                (x.path.ends_with("0505-condition.md") && c.side == OLD_SIDE).then_some(c.clone())
            })
            .expect("the base clause");
    let be = base.byte_start + base.byte_len;
    assert!(be < he);
    wording_refused(&f, n.cond_new, sig(OLD_SIDE, be - 1, 2), what);
    wording_refused(&f, n.cond_new, sig(OLD_SIDE, base.byte_start - 1, 2), what);
    // The same bytes on the new side are inside the head clause.
    let m = forged_wording(&f, n.cond_new, sig(NEW_SIDE, be - 1, 2));
    structural(&m).expect("inside the head clause");
    // The first and the last byte of each clause are inside.
    for (side, s, e) in [(NEW_SIDE, hs, he), (OLD_SIDE, base.byte_start, be)] {
        for (start, len) in [(s, 1), (e - 1, 1), (s, e - s)] {
            let m = forged_wording(&f, n.cond_new, sig(side, start, len));
            structural(&m).unwrap_or_else(|err| panic!("{side:?} {start} {len}: {err}"));
        }
    }
    // The other fixtures keep their honest signals of both sides.
    structural(&f.m).expect("honest");
}

// ---- the classes of a node that is an end of a match edge, or of none ----

#[test]
fn the_base_end_of_a_pair_has_no_class() {
    use WordingClass as C;
    use WordingRule as R;
    let f = wording_fx();
    let n = nodes_of(&f.m);
    let what = "class on a base clause";
    // The base clause of an in-place pair, and of the pair across two files.
    for at in [n.weak_old, n.move_from_old] {
        for (class, rule) in [
            (C::Weakened, R::Down),
            (C::Added, R::Add),
            (C::Removed, R::Remove),
            (C::Rescoped, R::ScopeCondition),
            (C::Reversed, R::Flip),
        ] {
            wording_refused(
                &f,
                at,
                |w| {
                    w.classes = vec![class];
                    w.rules = vec![rule];
                    w.confidence_milli = Some(500);
                },
                what,
            );
        }
    }
}

#[test]
fn a_head_end_of_a_pair_may_carry_any_class() {
    use WordingClass as C;
    use WordingRule as R;
    let f = wording_fx();
    let n = nodes_of(&f.m);
    for (class, rule) in [
        (C::Added, R::Add),
        (C::Removed, R::Remove),
        (C::Strengthened, R::UpMax),
        (C::Weakened, R::DownMax),
        (C::Reversed, R::Flip),
    ] {
        for at in [n.weak_new, n.move_to_new, n.wrapped_new] {
            let mut m = f.m.clone();
            let w = words(&mut m, at);
            w.classes = vec![class];
            w.rules = vec![rule];
            w.confidence_milli = Some(500);
            structural(&m).unwrap_or_else(|e| panic!("{class:?} on node {at}: {e}"));
        }
    }
}

#[test]
fn a_clause_with_no_partner_has_no_class_but_the_one_of_its_state() {
    use WordingClass as C;
    use WordingRule as R;
    let f = wording_fx();
    let n = nodes_of(&f.m);
    let what = "a class of a clause with no partner is not the one of its state";
    let set = |classes: Vec<C>, rules: Vec<R>| {
        move |w: &mut Wording| {
            w.confidence_milli = (!classes.is_empty()).then_some(900);
            w.classes = classes.clone();
            w.rules = rules.clone();
        }
    };
    // An added clause: `added` by `add` and no other.
    for (classes, rules) in [
        (vec![C::Removed], vec![R::Remove]),
        (vec![C::Added], vec![R::AddModal]),
        (vec![C::Strengthened], vec![R::Up]),
        (vec![C::Weakened], vec![R::Down]),
        (vec![C::Rescoped], vec![R::ScopeCondition]),
        (vec![C::Reversed], vec![R::Flip]),
        (vec![C::Added, C::Removed], vec![R::Add, R::Remove]),
        (vec![C::Added], vec![R::Add, R::AddModal]),
    ] {
        wording_refused(&f, n.added_new, set(classes, rules), what);
    }
    // A removed clause: `removed` by `remove` and no other.
    for (classes, rules) in [
        (vec![C::Added], vec![R::Add]),
        (vec![C::Removed], vec![R::RemoveModal]),
        (vec![C::Weakened], vec![R::Down]),
        (vec![C::Added, C::Removed], vec![R::Add, R::Remove]),
    ] {
        wording_refused(&f, n.removed_old, set(classes, rules), what);
    }
    // No class at all, and the class of the state, are honest.
    for (at, classes, rules) in [
        (n.added_new, vec![], vec![]),
        (n.added_new, vec![C::Added], vec![R::Add]),
        (n.removed_old, vec![], vec![]),
        (n.removed_old, vec![C::Removed], vec![R::Remove]),
    ] {
        let mut m = f.m.clone();
        set(classes, rules)(words(&mut m, at));
        structural(&m).unwrap_or_else(|e| panic!("node {at}: {e}"));
    }
}

// ---- the bytes of the file ----

/// Two paragraphs each of `Never`, `NEVER`, two words over a line break, an
/// apostrophe of three bytes, and a modal word after a two-byte letter. Each is
/// reworded at its end, so each has a pair.
fn case_fx() -> Fx {
    let mut repo = RepoBuilder::new();
    repo.write(
        "docs/adr/0700-case.md",
        "# 0700 Case\n\nNever merge on red.\n\nWe NEVER skip the log.\n\nTeams do\nnot ship and don\u{2019}t wait.\n\nZo\u{eb} must wait here.\n".as_bytes(),
    );
    let base = repo.commit("base");
    repo.write(
        "docs/adr/0700-case.md",
        "# 0700 Case\n\nNever merge on red today.\n\nWe NEVER skip the log now.\n\nTeams do\nnot ship and don\u{2019}t wait long.\n\nZo\u{eb} must wait there.\n".as_bytes(),
    );
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

/// The text of `0700-case.md` at the head commit, which the byte ranges of its
/// nodes are into.
const CASE_HEAD: &str = "# 0700 Case\n\nNever merge on red today.\n\nWe NEVER skip the log now.\n\nTeams do\nnot ship and don\u{2019}t wait long.\n\nZo\u{eb} must wait there.\n";

/// The head paragraph of `0700-case.md` that starts with `start`.
fn head_para(f: &Fx, start: &str) -> usize {
    clause_where(&f.m, start, |_, c| {
        c.side == NEW_SIDE
            && c.block_kind == BlockKind::Paragraph
            && CASE_HEAD
                .get(c.byte_start..c.byte_start + c.byte_len)
                .is_some_and(|t| t.starts_with(start))
    })
}

#[test]
fn the_modal_forms_of_the_lexicon_that_are_not_one_plain_word_are_honest() {
    let f = case_fx();
    // `Never` 800, `NEVER` 950, `do` and `not` over a line break, `don’t` with
    // an apostrophe of three bytes, and `must` after a letter of two bytes.
    let want = [
        ("Never", "lc.never", 800u16),
        ("We NEVER", "lc.never", 950),
        ("Teams do", "lc.do_not", 800),
        ("Zo\u{eb} must", "lc.must", 600),
    ];
    for (start, entry, confidence) in want {
        let at = head_para(&f, start);
        let first = &words_of(&f.m, at).modals[0];
        assert_eq!(
            (first.entry.as_str(), first.confidence_milli),
            (entry, confidence),
            "{start}"
        );
    }
    let teams = head_para(&f, "Teams do");
    let entries: Vec<&str> = words_of(&f.m, teams)
        .modals
        .iter()
        .map(|m| m.entry.as_str())
        .collect();
    assert_eq!(entries, ["lc.do_not", "lc.dont"]);
    f.passes(&f.m);
}

#[test]
fn the_text_at_a_modal_range_is_the_entry_it_names() {
    let f = case_fx();
    let at = head_para(&f, "Never");
    let what = "modal 0: text";
    // The range moves one byte, in each direction and in its end.
    wording_refused(&f, at, |w| w.modals[0].start += 1, what);
    let caps = head_para(&f, "We NEVER");
    wording_refused(&f, caps, |w| w.modals[0].start -= 1, what);
    wording_refused(&f, at, |w| w.modals[0].len += 1, what);
    wording_refused(&f, at, |w| w.modals[0].len -= 1, what);
    // Another entry of the table, with a confidence that it allows.
    wording_refused(
        &f,
        at,
        |w| {
            w.modals[0].entry = "lc.must".to_owned();
            w.modals[0].confidence_milli = 600;
        },
        what,
    );
    // An entry of the upper-case tier does not read lower-case text.
    wording_refused(
        &f,
        at,
        |w| {
            w.modals[0].entry = "caps.must".to_owned();
            w.modals[0].confidence_milli = 1000;
        },
        what,
    );
    // The text of a two-word entry needs both words: `do` alone is not `do not`.
    let teams = head_para(&f, "Teams do");
    wording_refused(
        &f,
        teams,
        |w| {
            w.modals[0].len = 2;
        },
        what,
    );
}

#[test]
fn the_text_check_reads_the_wording_fixture_too() {
    let f = wording_fx();
    let n = nodes_of(&f.m);
    let what = "modal 0: text";
    // `should` read as `must`, and as `shall`, a moved range, a longer range.
    wording_refused(
        &f,
        n.weak_new,
        |w| {
            w.modals[0].entry = "lc.must".to_owned();
            w.modals[0].confidence_milli = 600;
        },
        what,
    );
    wording_refused(
        &f,
        n.weak_new,
        |w| {
            w.modals[0].entry = "lc.shall".to_owned();
            w.modals[0].confidence_milli = 900;
        },
        what,
    );
    wording_refused(&f, n.weak_new, |w| w.modals[0].start += 1, what);
    wording_refused(&f, n.weak_new, |w| w.modals[0].len += 1, what);
    // The second modal of a node is named by its index.
    wording_refused(&f, n.both_new, |w| w.modals[1].start += 1, "modal 1: text");
}

#[test]
fn a_range_that_starts_inside_a_multi_byte_character_is_refused() {
    let f = case_fx();
    let at = head_para(&f, "Zo\u{eb}");
    let c = f.m.nodes[at].clause.clone().unwrap();
    // `Zoë` is 4 bytes; the second byte of `ë` is a continuation byte.
    let inside = c.byte_start + 3;
    wording_refused(
        &f,
        at,
        |w| {
            w.modals[0].start = inside;
            w.modals[0].len = 1;
        },
        "modal 0: text",
    );
}

#[test]
fn the_confidence_of_a_modal_is_the_one_of_the_case_of_its_text() {
    let f = case_fx();
    let what = "modal 0: confidence for the case of its text";
    // `Never` has a lower-case letter, so 800; 950 is its entry's value for the
    // capitals, and passes the model alone.
    let lower = head_para(&f, "Never");
    let m = forged_wording(&f, lower, |w| w.modals[0].confidence_milli = 950);
    structural(&m).expect("a value the entry has");
    wording_says(&f, &m, lower, what);
    // `NEVER` is all capitals, so 950, and 800 is the other value.
    let caps = head_para(&f, "We NEVER");
    let m = forged_wording(&f, caps, |w| w.modals[0].confidence_milli = 800);
    structural(&m).expect("a value the entry has");
    wording_says(&f, &m, caps, what);
}

// ---- what only the recompute knows ----

#[test]
fn a_class_swapped_for_another_with_its_rules_passes_every_rule_and_fails_the_recompute() {
    use WordingClass as C;
    use WordingRule as R;
    let f = wording_fx();
    let n = nodes_of(&f.m);
    // `strengthened` by `up` becomes `weakened` by `down`.
    wording_recomputed(
        &f,
        n.strong_new,
        |w| {
            w.classes = vec![C::Weakened];
            w.rules = vec![R::Down];
        },
        "nodes",
    );
    // A rule of the same class.
    wording_recomputed(&f, n.weak_new, |w| w.rules = vec![R::DownMax], "nodes");
    // A class on a head clause that the rules do not give, with a rule that does.
    wording_recomputed(
        &f,
        n.weak_new,
        |w| {
            w.classes = vec![C::Reversed];
            w.rules = vec![R::Flip];
        },
        "nodes",
    );
}

#[test]
fn a_dropped_modal_or_a_changed_confidence_passes_every_rule_and_fails_the_recompute() {
    let f = wording_fx();
    let n = nodes_of(&f.m);
    // The second modal word is gone.
    wording_recomputed(&f, n.both_new, |w| drop(w.modals.pop()), "nodes");
    // The first one is gone.
    wording_recomputed(&f, n.both_new, |w| drop(w.modals.remove(0)), "nodes");
    // The confidence of the node is not the lowest of its words.
    wording_recomputed(&f, n.weak_new, |w| w.confidence_milli = Some(600), "nodes");
    wording_recomputed(&f, n.weak_new, |w| w.confidence_milli = Some(1), "nodes");
    // A signal that moved one byte, inside its clause.
    let quant = n.quant_new;
    wording_recomputed(&f, quant, |w| w.signals[1].start += 1, "nodes");
}

#[test]
fn a_modal_word_inside_a_code_span_passes_every_rule_and_fails_the_recompute() {
    // `must` in a code span is the text of an entry, at a range inside its clause,
    // and no modal word: the scan masks code spans. Only the recompute knows.
    let f = wording_fx();
    let at = para(&f.m, "0508-masked.md", NEW_SIDE);
    let c = f.m.nodes[at].clause.clone().unwrap();
    assert!(c.wording.is_none());
    let head = review_testkit::wording_changes_files()
        .into_iter()
        .find(|(path, ..)| path.ends_with("0508-masked.md"))
        .and_then(|(_, _, head)| head)
        .expect("the head text");
    let start = head.find("`must`").expect("a code span") + 1;
    let mut m = f.m.clone();
    cf(&mut m.nodes[at]).wording = Some(Wording {
        classes: vec![],
        rules: vec![],
        confidence_milli: None,
        modals: vec![Modal {
            start,
            len: 4,
            entry: "lc.must".to_owned(),
            confidence_milli: 600,
        }],
        modals_cut: None,
        signals: vec![],
    });
    f.recompute_fails(&m, "nodes");
}

// ---- the byte budget and the steps ----

#[test]
fn the_wording_of_the_nodes_counts_to_the_clause_byte_cap_of_the_check() {
    let f = wording_fx();
    let at = nodes_of(&f.m).weak_new;
    let said = |n: usize| {
        format!("{n} bytes of paths, headings and containers, at most {MAX_CLAUSE_BYTES}")
    };
    let total = clause_bytes(&f.m);
    // The wording is part of the total: without it the total is smaller by 64 and
    // by 160 for each modal and signal of each node.
    let mut bare = f.m.clone();
    let mut extra = 0usize;
    for node in bare.nodes.iter_mut().filter(|n| n.clause.is_some()) {
        if let Some(w) = cf(node).wording.take() {
            extra += 64 + 160 * (w.modals.len() + w.signals.len());
        }
    }
    assert!(extra > 0);
    assert_eq!(clause_bytes(&bare) + extra, total);
    // Exactly the budget is not too many; one byte more is.
    let pad = MAX_CLAUSE_BYTES - (total - json_len(&f.m.nodes[at].path));
    let mut m = f.m.clone();
    m.nodes[at].path = "x".repeat(pad);
    assert_eq!(clause_bytes(&m), MAX_CLAUSE_BYTES);
    let got = message(f.independent(&m, &Options::default()));
    assert!(!got.contains("bytes of paths"), "{got}");
    m.nodes[at].path = "x".repeat(pad + 1);
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &said(MAX_CLAUSE_BYTES + 1));
    // The wording of one node of 16 modals and 16 signals is the one that tips
    // it over, and is not counted when it is absent.
    let mut m = f.m.clone();
    m.nodes[at].path = "x".repeat(pad - 160);
    let w = words(&mut m, at);
    let modal = w.modals[0].clone();
    w.modals = vec![modal; 2];
    assert_eq!(clause_bytes(&m), MAX_CLAUSE_BYTES);
    let got = message(f.independent(&m, &Options::default()));
    assert!(!got.contains("bytes of paths"), "{got}");
    words(&mut m, at).signals = vec![a_signal(WordingRule::ScopeCondition, NEW_SIDE, 0, 1); 1];
    let got = f.fails(&m, "graph_clause");
    says(got, "graph_clause", &said(MAX_CLAUSE_BYTES + 160));
}

#[test]
fn the_steps_of_the_wording_check_are_counted_and_linear_in_the_wording() {
    let f = wording_fx();
    reset_wording_steps();
    structural(&f.m).expect("honest");
    let matches =
        f.m.edges
            .iter()
            .filter(|e| e.kind == EdgeKind::ClauseMatches)
            .count();
    let held: usize =
        f.m.nodes
            .iter()
            .filter_map(|n| n.clause.as_ref()?.wording.as_ref())
            .map(|w| 1 + w.modals.len() + w.signals.len() + w.classes.len() + w.rules.len())
            .sum();
    assert!(matches > 0 && held > 0);
    // One step for each match edge, for each node that has wording and for each
    // modal, signal, class and rule of it.
    assert_eq!(wording_steps(), matches + held);

    // A node of the most the engine makes (16 modals, 16 signals, 6 classes, 12
    // rules, though not an honest one) adds what it holds, and no more.
    let at = nodes_of(&f.m).both_new;
    let c = f.m.nodes[at].clause.clone().unwrap();
    let mut m = f.m.clone();
    let w = words(&mut m, at);
    w.modals = spread(&c, 16);
    w.signals = vec![a_signal(WordingRule::ScopeCondition, NEW_SIDE, c.byte_start, 1); 16];
    w.classes = WordingClass::ALL.to_vec();
    w.rules = WordingRule::ALL.to_vec();
    w.confidence_milli = Some(500);
    reset_wording_steps();
    let _ = structural(&m);
    // The classes are not exactly `rescoped`, so the check stops at the signals,
    // after the nodes before this one and the modals, classes and rules of it.
    let before: usize = f.m.nodes[..at]
        .iter()
        .filter_map(|n| n.clause.as_ref()?.wording.as_ref())
        .map(|w| 1 + w.modals.len() + w.signals.len() + w.classes.len() + w.rules.len())
        .sum();
    assert_eq!(
        wording_steps(),
        matches + before + 1 + 16 + WordingClass::ALL.len() + WordingRule::ALL.len()
    );
}

// ---- the work of reading the gap of a modal word (M3.3 review F1, F2) ----------
//
// A line break and the prefix of its container are one gap unit, and the prefix
// is a run of any length, so the verifier reads the gap of each modal word it
// checks: the bytes read are charged to the scan budget (`MAX_TEXT_SCAN`).

/// A governance file whose one paragraph is `MUST`, a line break, `gap` spaces and
/// `NOT`. The head adds a word at the end of the paragraph.
fn gap_fx(gap: usize) -> Fx {
    let text = |end: &str| {
        format!(
            "# 0801 Gap\n\nYou MUST\n{}NOT run it{end}\n",
            " ".repeat(gap)
        )
    };
    let mut repo = RepoBuilder::new();
    repo.write("docs/adr/0801-gap.md", text(".").as_bytes());
    let base = repo.commit("base");
    repo.write("docs/adr/0801-gap.md", text(" today.").as_bytes());
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

/// A governance file added at the head, whose one paragraph is `MUST`, a line
/// break, `gap` spaces and `NOT`: one clause node, with no partner.
fn gap_added_fx(gap: usize) -> Fx {
    let mut repo = RepoBuilder::new();
    repo.write("README.md", b"# Notes\n");
    let base = repo.commit("base");
    repo.write(
        "docs/adr/0803-added.md",
        format!("# 0803 Added\n\nYou MUST\n{}NOT run it.\n", " ".repeat(gap)).as_bytes(),
    );
    let head = repo.commit("head");
    fx(Scenario { repo, base, head })
}

/// The work that `check_wording_text` charged for `m`, which must pass the check
/// of the bytes under the default budget.
fn wording_text_cost_of(f: &Fx, m: &Model) -> usize {
    let repo = Repo::open(f.s.repo.path()).unwrap();
    reset_wording_text_cost();
    graph_checks::check_graph_bytes(&repo, m, &Options::default()).expect("the bytes pass");
    wording_text_cost()
}

#[test]
fn the_gap_of_a_modal_is_charged_to_the_scan_budget_by_the_bytes_it_reads() {
    // `MUST NOT` with a gap of `n` spaces after a line break is on both sides:
    // each reads the line break and the `n` spaces, and nothing else.
    for n in [50_000usize, 100_000, 200_000] {
        let f = gap_fx(n);
        f.passes(&f.m);
        let cost = wording_text_cost_of(&f, &f.m);
        assert!(
            2 * n <= cost && cost <= 2 * n + 64,
            "{cost} for two gaps of {n}"
        );
    }
}

#[test]
fn a_modal_is_charged_its_gap_and_one_for_the_word() {
    // `MUST`, a line break and 10 spaces: 11 bytes of gap and 1 for the word.
    let f = gap_added_fx(10);
    assert_eq!(wording_text_cost_of(&f, &f.m), 12);
    let f = gap_added_fx(0);
    assert_eq!(wording_text_cost_of(&f, &f.m), 2);
}

#[test]
fn sixteen_modals_each_followed_by_a_long_gap_cost_no_more_than_the_clause_has_bytes() {
    // 16 forms of `must not`, each with a gap of 20,000 spaces after a line break.
    let gap = 20_000usize;
    let para = |tail: &str| {
        format!(
            "{}{tail}\n",
            format!("must\n{}not ok. ", " ".repeat(gap)).repeat(16)
        )
    };
    let mut repo = RepoBuilder::new();
    repo.write(
        "docs/adr/0802-gaps.md",
        format!("# 0802 Gaps\n\n{}", para("a")).as_bytes(),
    );
    let base = repo.commit("base");
    repo.write(
        "docs/adr/0802-gaps.md",
        format!("# 0802 Gaps\n\n{}", para("b")).as_bytes(),
    );
    let head = repo.commit("head");
    let f = fx(Scenario { repo, base, head });
    f.passes(&f.m);
    let held: Vec<usize> =
        f.m.nodes
            .iter()
            .filter_map(|n| n.clause.as_ref()?.wording.as_ref().map(|w| w.modals.len()))
            .collect();
    assert_eq!(held, [16, 16], "two clauses of 16 modals");
    let bytes: usize =
        f.m.nodes
            .iter()
            .filter_map(|n| n.clause.as_ref())
            .map(|c| c.byte_len)
            .sum();
    let cost = wording_text_cost_of(&f, &f.m);
    // Each of the 32 modals reads its gap of 20,001 bytes: 640,032 in all, which
    // is under the 649,000 or so bytes of the two clauses.
    assert!(
        32 * gap <= cost && cost <= 32 * (gap + 16) && cost <= bytes,
        "{cost} for 32 gaps of {gap} in {bytes} bytes"
    );
}

#[test]
fn a_budget_that_the_gaps_exhaust_gives_graph_wording() {
    let f = gap_fx(100_000);
    let cost = wording_text_cost_of(&f, &f.m);
    assert!(cost > 0, "nothing was charged");
    {
        let _caps = Caps::set(usize::MAX, cost);
        f.independent(&f.m, &Options::default())
            .expect("exactly the budget");
    }
    let _caps = Caps::set(usize::MAX, cost - 1);
    let got = f.fails(&f.m, "graph_wording");
    assert!(
        got.starts_with("graph_wording (node ") && got.ends_with(": modal 0: scan budget)"),
        "{got}"
    );
}

#[test]
fn many_clause_nodes_over_one_long_gap_are_charged_for_each_and_the_budget_ends_the_flood() {
    // A hostile model: 400 clause nodes with the same byte range (the checks of
    // the model alone do not refuse a range that another node has), each over a
    // gap of 100,000 bytes. Reading each costs its gap, so the cost is that of one
    // node times the number of nodes, and it stops at the budget: the work does not
    // grow with the nodes times their range once the budget is spent.
    let f = gap_added_fx(100_000);
    let one = wording_text_cost_of(&f, &f.m);
    assert!((100_000..=100_064).contains(&one), "{one}");
    let head =
        f.m.nodes
            .iter()
            .position(|n| {
                n.clause
                    .as_ref()
                    .and_then(|c| c.wording.as_ref())
                    .is_some_and(|w| !w.modals.is_empty())
            })
            .unwrap();
    let own =
        f.m.edges
            .iter()
            .find(|e| e.kind == EdgeKind::InClause && e.to == f.m.nodes[head].id)
            .expect("the edge of the clause")
            .clone();
    let mut m = f.m.clone();
    // Every clone has its own id, an edge and the byte range of the original.
    for k in 0..400 {
        let id = format!("{:064x}", k + 1);
        m.nodes.push(Node {
            id: id.clone(),
            ..m.nodes[head].clone()
        });
        m.edges.push(
            Edge::new(
                EdgeKind::InClause,
                own.from.clone(),
                id,
                Provenance::Deterministic,
                own.evidence.clone(),
                own.evidence_total,
                None,
            )
            .expect("an edge"),
        );
    }
    let m = sorted(m);
    f.independent(&m, &Options::default())
        .expect("no check of the model alone refuses an overlap: the recompute does");
    // The honest node and its 400 clones, each over the same 100,000 bytes.
    let all = wording_text_cost_of(&f, &m);
    assert_eq!(all, 401 * one, "{all} for 401 nodes of {one}");
    let budget = 10 * one + one / 2;
    let _caps = Caps::set(usize::MAX, budget);
    let got = f.fails(&m, "graph_wording");
    assert!(got.ends_with("scan budget)"), "{got}");
    // One run of the check of the bytes charges the budget and no more: ten nodes
    // and a half, not the 401 nodes of the model.
    let repo = Repo::open(f.s.repo.path()).unwrap();
    reset_wording_text_cost();
    graph_checks::check_graph_bytes(&repo, &m, &Options::default()).expect_err("over the budget");
    assert_eq!(
        wording_text_cost(),
        10 * one,
        "ten nodes of {one} fit {budget}"
    );
}
