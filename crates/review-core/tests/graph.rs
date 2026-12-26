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
