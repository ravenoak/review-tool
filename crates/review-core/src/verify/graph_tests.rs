//! Forged models for the graph checks (M1.5a Task 27, R74, ADR 0017).
//!
//! Each model is an honest one, built by the engine, with one field tampered.
//! `independent_checks` stops before the recompute, so a failure here is the
//! named check and not the rebuild that would refuse any model that differs
//! from the engine's. `check_conservation` is run on the same model too and
//! must give the same code.

use super::*;
use crate::escape_text;
use crate::model::graph::{
    DocState, Edge, EdgeKind, Node, NodeKind, Provenance, Scope, Span, SpanSide, doc_id, finish,
    provenance_allowed,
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
    assert_eq!(
        rich.m.edges.len() - of(&rich.m, EdgeKind::Defines),
        3,
        "{:?}",
        rich.m.edges
    );
    assert_eq!(rich.m.edges[0].kind, EdgeKind::MovedFrom);
    assert_eq!(rich.m.edges[0].evidence.len(), 6);
    assert_eq!(docs_in(&rich.m), 1);
    assert_eq!(docs.m.nodes.len(), 3);
    assert_eq!(group.m.edges.len() - of(&group.m, EdgeKind::Defines), 12);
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
/// at most 64 `uses` edges from each symbol node, and at most 100,000 (R78).
fn honest_edge_bound(m: &Model) -> usize {
    let moves: usize = m.hunks.iter().map(|h| h.old_len / 2).sum();
    let symbols = m.nodes.iter().filter(|n| n.kind != NodeKind::Doc).count();
    m.hunks.len() * 9
        + moves.min(50_000)
        + (symbols * m.hunks.len()).min(100_000)
        + (symbols * 64).min(100_000)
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
    graph_checks::check_move_bytes(&repo, &f.m, &tiny).expect("honest");
    graph_checks::check_move_bytes(&repo, &f.m, &big).expect("honest");
    let mut m = f.m.clone();
    m.edges[at].evidence.swap(1, 3);
    graph_checks::check_move_bytes(&repo, &m, &tiny).expect("skipped, not failed");
    assert!(graph_checks::check_move_bytes(&repo, &m, &big).is_err());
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
// Task 34 adds the symbol-specific checks (`graph_symbol`). These tests pin what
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
    let file = f.m.hunks[0].file;
    let own = kind_at(&f.m, EdgeKind::Uses);
    // Changed to changed, and affected to changed, are shaped right: only the
    // recompute knows whether the edge should exist.
    for from in [&alpha, &caller] {
        let mut m = f.m.clone();
        m.edges
            .push(uses_between(from, &beta, Provenance::Inferred, file));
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
    // 3 symbol nodes, 2 hunks: 2 * 9 + 3 * 2 + 3 * 64 in all.
    let cap = f.m.hunks.len() * 9 + 3 * f.m.hunks.len() + 3 * 64;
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
    let file = f.m.hunks[0].file;
    let mut m = f.m.clone();
    m.edges
        .push(uses_between(&alpha, &beta, Provenance::Inferred, file));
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
    // The four codes of the unchanged-file scan (R79, R81) pass the checks that
    // read the model alone, and the recompute says they are not true here.
    let known = [
        "uses_bytes",
        "uses_files",
        "uses_parse_budget",
        "uses_unparsed",
    ];
    let mut m = f.m.clone();
    m.graph.incomplete = known.map(str::to_owned).to_vec();
    f.recompute_fails(&m, "graph");
    // Each is one of the 16 known codes alone, and out of order is refused.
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
    // Two hunks, two symbol nodes: at most hunks * 9 + 2 * 2 edges of the other
    // kinds, and 2 * 64 of `uses` (R78, R80). A model with more is refused by
    // count, before any edge is read.
    let mut m = f.m.clone();
    let at = kind_at(&m, EdgeKind::Defines);
    let cap = m.hunks.len() * 9 + m.nodes.len() * m.hunks.len() + m.nodes.len() * 64;
    m.edges = vec![m.edges[at].clone(); cap + 10];
    let got = f.fails(&m, "graph_span");
    assert!(got.contains("edges, at most"), "{got}");
    // With no symbol node the extra room is not there.
    let d = docs();
    let before: usize =
        d.m.hunks.len() * 9 + d.m.hunks.iter().map(|h| h.old_len / 2).sum::<usize>();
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
    f.recompute_fails(&sorted(m), "edges");
}
