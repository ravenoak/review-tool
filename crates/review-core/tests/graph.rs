//! The change graph in the public model (M1.5a, ADR 0024, R68 to R74).

use review_core::{Options, build_model};
use review_testkit::{RepoBuilder, Scenario};

/// One file, edited in place: no move, no group, no doc.
fn simple() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("src/lib.rs", b"fn one() {}\n");
    let base = repo.commit("base");
    repo.write("src/lib.rs", b"fn one() {}\nfn two() {}\n");
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

#[test]
fn every_model_has_an_empty_graph_when_nothing_relates() {
    let s = simple();
    let json = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"))
        .to_json();
    // The three keys come after `hunks` and before `not_analyzed`, always.
    let hunks = json.find("\n  \"hunks\": [").expect("hunks key");
    let nodes = json.find("\n  \"nodes\": [],").expect("nodes key, empty");
    let edges = json.find("\n  \"edges\": [],").expect("edges key, empty");
    let graph = json
        .find("\n  \"graph\": {\n    \"incomplete\": []\n  },")
        .expect("graph key, empty");
    let not_analyzed = json.find("\n  \"not_analyzed\"").expect("not_analyzed key");
    assert!(hunks < nodes && nodes < edges && edges < graph && graph < not_analyzed);
}

// ---- group edges (M1.5a Task 24, R70) ----

use review_core::check_conservation;
use review_core::model::Model;
use review_core::model::graph::{EdgeKind, Provenance, SpanSide};

fn model_of(s: &Scenario) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

/// The id of the one hunk of the file at `path`.
fn hunk_id(m: &Model, path: &str) -> String {
    let file = m
        .files
        .iter()
        .position(|f| f.new_path.as_deref() == Some(path))
        .unwrap_or_else(|| panic!("no file {path:?}"));
    let found: Vec<_> = m.hunks.iter().filter(|h| h.file == file).collect();
    assert_eq!(found.len(), 1, "{path}");
    found[0].id.clone()
}

/// The ids of the twelve group members, `calls/c00.rs` to `calls/c11.rs`.
fn member_ids(m: &Model) -> Vec<String> {
    (0..12)
        .map(|n| hunk_id(m, &format!("calls/c{n:02}.rs")))
        .collect()
}

#[test]
fn the_deviant_c13_deviates_from_the_representative() {
    let s = review_testkit::mechanical_group_with_deviant();
    let m = model_of(&s);
    let ids = member_ids(&m);
    let rep = ids.iter().min().expect("members").clone();
    let c13 = hunk_id(&m, "calls/c13.rs");
    let from_c13: Vec<_> = m.edges.iter().filter(|e| e.from == c13).collect();
    assert_eq!(from_c13.len(), 1, "{from_c13:?}");
    let e = from_c13[0];
    assert_eq!(e.kind, EdgeKind::DeviatesFrom);
    assert_eq!(e.to, rep);
    assert_eq!(e.provenance, Provenance::Deterministic);
    assert_eq!(e.evidence_total, 2);
    assert_eq!(e.evidence.len(), 2);
    assert!(e.evidence.iter().all(|s| s.side == SpanSide::New));
    assert_eq!(e.scope, None);
    // Eleven members point at the representative, which has no edge of its own.
    let same: Vec<_> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::SameEditAs)
        .collect();
    assert_eq!(same.len(), 11);
    assert!(same.iter().all(|e| e.to == rep && e.from != rep));
    assert!(
        same.iter()
            .all(|e| e.provenance == Provenance::Deterministic)
    );
    assert_eq!(m.edges.len(), 12, "no other edge exists");
    assert!(m.nodes.is_empty());
    assert!(m.graph.incomplete.is_empty());
    check_conservation(s.repo.path(), &m, &Options::default())
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
}

#[test]
fn c12_the_superset_has_no_edge() {
    // Issue #82: `calls/c12.rs` has the removed line of the group plus a second
    // edit in the same hunk. It is not a member and not a deviant, so it has no
    // edge, in either direction. The same holds for the unrelated edit.
    let s = review_testkit::mechanical_group_with_deviant();
    let m = model_of(&s);
    // The model has the group, so the test is not vacuous.
    assert_eq!(m.edges.len(), 12);
    for path in ["calls/c12.rs", "calls/other.rs"] {
        let id = hunk_id(&m, path);
        assert!(
            m.edges.iter().all(|e| e.from != id && e.to != id),
            "{path} has an edge"
        );
    }
}

#[test]
fn the_group_edges_carry_the_new_side_spans_of_both_hunks() {
    let s = review_testkit::mechanical_group_with_deviant();
    let m = model_of(&s);
    assert_eq!(m.edges.len(), 12);
    let rep = member_ids(&m).into_iter().min().expect("members");
    let rep_hunk = m.hunks.iter().find(|h| h.id == rep).expect("rep hunk");
    let want = |h: &review_core::model::ModelHunk| review_core::model::graph::Span {
        file: h.file,
        side: SpanSide::New,
        start: h.new_start,
        len: h.new_len,
    };
    for e in &m.edges {
        let from = m.hunks.iter().find(|h| h.id == e.from).expect("from hunk");
        assert_eq!(e.evidence, [want(from), want(rep_hunk)]);
    }
}
