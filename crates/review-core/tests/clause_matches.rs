//! Matches of clauses in the model (M3.2, Task 53): `clause_matches` edges, the
//! `modified` state of a pair, partner nodes, and the exact pass across files.
//! The tests of the caps that need crate-private counters are unit tests in
//! `src/model/clause_stage.rs`.
//!
//! Every fixture is synthetic, with invented names. The scores are worked out
//! by hand: the Dice score of the sets of lower-cased words, in thousandths
//! (`2 * shared / (words of one + words of the other)`).

use std::collections::BTreeSet;

use review_core::model::graph::{
    ClauseRelation, ClauseVia, DocState, Edge, EdgeKind, Node, NodeKind, Provenance, SpanSide,
};
use review_core::model::{Model, Reason};
use review_core::{Options, build_model, check_conservation};
use review_testkit::Scenario;

fn build(s: &Scenario) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

/// The model of `s`, which `check_conservation` accepts: the verifier and the
/// recompute agree with the stage.
fn checked(s: &Scenario) -> Model {
    let m = build(s);
    check_conservation(s.repo.path(), &m, &Options::default())
        .unwrap_or_else(|e| panic!("check: {e}"));
    m
}

fn clause_nodes(m: &Model) -> Vec<&Node> {
    m.nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Clause)
        .collect()
}

fn edges_of(m: &Model, kind: EdgeKind) -> Vec<&Edge> {
    m.edges.iter().filter(|e| e.kind == kind).collect()
}

fn node<'a>(m: &'a Model, id: &str) -> &'a Node {
    m.nodes
        .iter()
        .find(|n| n.id == id)
        .unwrap_or_else(|| panic!("no node {id}"))
}

fn start(n: &Node) -> usize {
    n.clause.as_ref().expect("clause fields").span.start
}

/// A pair as the model says it: the head clause (new side) and the base clause
/// (old side) by path and first line, and what the edge holds.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Got {
    head: (String, usize),
    base: (String, usize),
    via: ClauseVia,
    similarity_milli: u16,
    text_equal: bool,
    relation: ClauseRelation,
    ambiguous: bool,
    provenance: Provenance,
}

fn pairs(m: &Model) -> Vec<Got> {
    let mut v: Vec<Got> = edges_of(m, EdgeKind::ClauseMatches)
        .into_iter()
        .map(|e| {
            let (head, base) = (node(m, &e.from), node(m, &e.to));
            let x = e.matched.expect("a clause_matches edge has `matched`");
            Got {
                head: (head.path.clone(), start(head)),
                base: (base.path.clone(), start(base)),
                via: x.via,
                similarity_milli: x.similarity_milli,
                text_equal: x.text_equal,
                relation: x.relation,
                ambiguous: x.ambiguous,
                provenance: e.provenance,
            }
        })
        .collect();
    v.sort();
    v
}

/// The pairs of one file (the head side).
fn pairs_in<'a>(all: &'a [Got], path: &str) -> Vec<&'a Got> {
    all.iter().filter(|g| g.head.0 == path).collect()
}

/// (side, first line, state) of the nodes of a file, sorted.
fn nodes_in(m: &Model, path: &str) -> Vec<(SpanSide, usize, DocState)> {
    let mut v: Vec<_> = clause_nodes(m)
        .into_iter()
        .filter(|n| n.path == path)
        .map(|n| (n.clause.as_ref().expect("fields").side, start(n), n.state))
        .collect();
    v.sort();
    v
}

const ADR: &str = "docs/adr/";

fn adr(name: &str) -> String {
    format!("{ADR}{name}")
}

#[allow(clippy::too_many_arguments)]
fn want(
    head: (&str, usize),
    base: (&str, usize),
    via: ClauseVia,
    similarity_milli: u16,
    relation: ClauseRelation,
) -> Got {
    let text_equal = similarity_milli == 1000;
    Got {
        head: (adr(head.0), head.1),
        base: (adr(base.0), base.1),
        via,
        similarity_milli,
        text_equal,
        relation,
        ambiguous: false,
        provenance: if text_equal {
            Provenance::Deterministic
        } else {
            Provenance::Approximate
        },
    }
}

// ---- the scenario `clause_matches` ---------------------------------------------

#[test]
fn a_modified_and_a_reworded_paragraph_are_pairs_by_their_words() {
    // "...before you merge." to "...before you release.": eleven words each, ten
    // shared, 2 * 10 / 22 = 0.909. "Every release needs a named owner who signs
    // the notes." (ten words) to "A named owner signs the release notes and the
    // tag." (nine): seven shared, 2 * 7 / 19 = 0.737.
    let m = checked(&review_testkit::clause_matches());
    let f = "0300-edits.md";
    assert_eq!(
        pairs_in(&pairs(&m), &adr(f)),
        [
            &want(
                (f, 4),
                (f, 4),
                ClauseVia::BlockSimilar,
                909,
                ClauseRelation::InPlace
            ),
            &want(
                (f, 6),
                (f, 6),
                ClauseVia::BlockSimilar,
                737,
                ClauseRelation::InPlace
            ),
        ]
    );
    use DocState::Modified;
    use SpanSide::{New, Old};
    assert_eq!(
        nodes_in(&m, &adr(f)),
        [
            (Old, 4, Modified),
            (Old, 6, Modified),
            (New, 4, Modified),
            (New, 6, Modified),
        ]
    );
}

#[test]
fn a_paragraph_that_moves_to_another_section_is_a_moved_pair_of_equal_text() {
    let m = checked(&review_testkit::clause_matches());
    let f = "0301-moved.md";
    assert_eq!(
        pairs_in(&pairs(&m), &adr(f)),
        [&want(
            (f, 10),
            (f, 4),
            ClauseVia::BlockExact,
            1000,
            ClauseRelation::Moved
        )]
    );
    // The sections around it did not change, so no other clause has a node.
    assert_eq!(
        nodes_in(&m, &adr(f)),
        [
            (SpanSide::Old, 4, DocState::Modified),
            (SpanSide::New, 10, DocState::Modified),
        ]
    );
}

#[test]
fn a_step_that_moves_to_the_front_of_its_section_is_a_reordered_pair() {
    let m = checked(&review_testkit::clause_matches());
    let f = "0302-reordered.md";
    // The other three steps keep their order: in place, and no hunk meets them,
    // so they have no edge.
    assert_eq!(
        pairs_in(&pairs(&m), &adr(f)),
        [&want(
            (f, 4),
            (f, 10),
            ClauseVia::BlockExact,
            1000,
            ClauseRelation::Reordered
        )]
    );
}

#[test]
fn a_renamed_heading_is_a_pair_of_its_words() {
    // "Review process" and "Review steps": one shared word of two and two,
    // 2 * 1 / 4 = 0.5. The paragraph under it did not change and has no node.
    let m = checked(&review_testkit::clause_matches());
    let f = "0303-heading.md";
    assert_eq!(
        pairs_in(&pairs(&m), &adr(f)),
        [&want(
            (f, 2),
            (f, 2),
            ClauseVia::BlockSimilar,
            500,
            ClauseRelation::InPlace
        )]
    );
    assert_eq!(nodes_in(&m, &adr(f)).len(), 2);
    for n in clause_nodes(&m).iter().filter(|n| n.path == adr(f)) {
        assert_eq!(
            n.clause.as_ref().expect("fields").block_kind,
            review_core::model::graph::BlockKind::Heading
        );
    }
}

#[test]
fn a_split_paragraph_pairs_with_the_part_that_has_more_of_its_words() {
    // The paragraph has thirteen distinct words. The first part has seven of
    // them, 2 * 7 / 20 = 0.700, the second has six, 2 * 6 / 19 = 0.632. The
    // first part is the pair and the second is an added clause.
    let m = checked(&review_testkit::clause_matches());
    let f = "0304-split.md";
    assert_eq!(
        pairs_in(&pairs(&m), &adr(f)),
        [&want(
            (f, 2),
            (f, 2),
            ClauseVia::BlockSimilar,
            700,
            ClauseRelation::InPlace
        )]
    );
    use DocState::{Added, Modified};
    use SpanSide::{New, Old};
    assert_eq!(
        nodes_in(&m, &adr(f)),
        [(Old, 2, Modified), (New, 2, Modified), (New, 4, Added)]
    );
}

#[test]
fn a_copy_that_is_deleted_is_removed_and_the_copies_that_stay_have_no_node() {
    // Three equal paragraphs become two. The line diff deletes the last copy
    // (old line 8). The first two copies pair in order with the two that stay,
    // no hunk meets them and they have no node and no edge.
    let m = checked(&review_testkit::clause_matches());
    let f = adr("0305-duplicates.md");
    assert_eq!(nodes_in(&m, &f), [(SpanSide::Old, 8, DocState::Removed)]);
    assert!(pairs_in(&pairs(&m), &f).is_empty());
}

#[test]
fn a_paragraph_that_is_only_re_wrapped_is_a_modified_pair_of_equal_text() {
    // The words are the same and the line breaks are not: the text digest is
    // equal, so the pair is deterministic and scored 1000, and both clauses meet
    // a hunk, so both are `modified`.
    let m = checked(&review_testkit::clause_matches());
    let f = "0306-wrapped.md";
    assert_eq!(
        pairs_in(&pairs(&m), &adr(f)),
        [&want(
            (f, 2),
            (f, 2),
            // The whole section, with its heading, is equal once white space is
            // collapsed, so the first pass pairs it.
            ClauseVia::SectionExact,
            1000,
            ClauseRelation::InPlace
        )]
    );
    let e = pairs(&m)
        .into_iter()
        .find(|g| g.head.0 == adr(f))
        .expect("the pair");
    assert!(e.text_equal);
    assert_eq!(e.provenance, Provenance::Deterministic);
    assert_eq!(
        nodes_in(&m, &adr(f)),
        [
            (SpanSide::Old, 2, DocState::Modified),
            (SpanSide::New, 2, DocState::Modified),
        ]
    );
}

#[test]
fn a_file_that_does_not_change_has_no_node() {
    let m = checked(&review_testkit::clause_matches());
    assert!(nodes_in(&m, &adr("0310-quiet.md")).is_empty());
    assert!(
        m.files
            .iter()
            .all(|f| f.new_path.as_deref() != Some(&adr("0310-quiet.md")))
    );
}

// ---- partner nodes -----------------------------------------------------------------

/// A pair of which one clause meets a hunk and the other does not: the head copy
/// that stays pairs with the first base copy, which a hunk deletes, and the second
/// base copy, which no hunk meets, has no partner and so no node.
#[test]
fn a_clause_that_meets_no_hunk_is_a_node_when_its_partner_does() {
    let m = checked(&review_testkit::clause_matches());
    let f = adr("0311-partner.md");
    let in_clause: BTreeSet<&str> = edges_of(&m, EdgeKind::InClause)
        .into_iter()
        .map(|e| e.to.as_str())
        .collect();
    let partners: Vec<&Node> = clause_nodes(&m)
        .into_iter()
        .filter(|n| n.path == f && !in_clause.contains(n.id.as_str()))
        .collect();
    assert_eq!(partners.len(), 1, "{:?}", nodes_in(&m, &f));
    let p = partners[0];
    assert_eq!(p.state, DocState::Modified);
    assert_eq!(p.clause.as_ref().expect("fields").side, SpanSide::New);
    // The one edge it is on is the match edge, and its end across has a hunk.
    let ends: Vec<&Edge> = m
        .edges
        .iter()
        .filter(|e| e.from == p.id || e.to == p.id)
        .collect();
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].kind, EdgeKind::ClauseMatches);
    assert!(in_clause.contains(ends[0].to.as_str()));
    // The second base copy (line 6) is not paired and no hunk meets it: no node.
    assert!(
        !nodes_in(&m, &f)
            .iter()
            .any(|(side, line, _)| *side == SpanSide::Old && *line == 6),
        "{:?}",
        nodes_in(&m, &f)
    );
}

#[test]
fn every_node_has_an_in_clause_edge_or_is_an_end_of_one_match_edge_and_no_pair_is_all_partner() {
    let m = checked(&review_testkit::clause_matches());
    let nodes = clause_nodes(&m);
    assert!(nodes.len() > 20, "a floor: there are nodes to check");
    let in_clause: BTreeSet<&str> = edges_of(&m, EdgeKind::InClause)
        .into_iter()
        .map(|e| e.to.as_str())
        .collect();
    let matches = edges_of(&m, EdgeKind::ClauseMatches);
    assert!(matches.len() >= 8, "a floor: {} pairs", matches.len());
    for n in &nodes {
        let ends = matches
            .iter()
            .filter(|e| e.from == n.id || e.to == n.id)
            .count();
        // A clause is in at most one pair.
        assert!(ends <= 1, "{}: {ends} match edges", n.path);
        assert!(
            in_clause.contains(n.id.as_str()) || ends == 1,
            "{} line {}: no edge",
            n.path,
            start(n)
        );
        // `modified` is the state of an end of a pair and of no other clause.
        assert_eq!(n.state == DocState::Modified, ends == 1, "{}", n.path);
    }
    // An edge for a pair needs a hunk at one end at least: no edge between two
    // clauses that no hunk meets.
    for e in &matches {
        assert!(
            in_clause.contains(e.from.as_str()) || in_clause.contains(e.to.as_str()),
            "a match edge of two clauses that no hunk meets"
        );
    }
}

// ---- what an edge says ---------------------------------------------------------------

#[test]
fn a_match_edge_runs_from_the_head_clause_to_the_base_clause_and_shows_both_spans() {
    let m = checked(&review_testkit::clause_matches());
    let edges = edges_of(&m, EdgeKind::ClauseMatches);
    assert!(edges.len() >= 8, "a floor: {}", edges.len());
    for e in edges {
        let (head, base) = (node(&m, &e.from), node(&m, &e.to));
        let (h, b) = (
            head.clause.as_ref().expect("fields"),
            base.clause.as_ref().expect("fields"),
        );
        assert_eq!((h.side, b.side), (SpanSide::New, SpanSide::Old));
        assert_eq!(
            e.evidence,
            vec![b.span, h.span],
            "the old span, then the new"
        );
        assert_eq!(e.evidence_total, 2);
        assert_eq!(
            (head.state, base.state),
            (DocState::Modified, DocState::Modified)
        );
        let x = e.matched.expect("matched");
        // Deterministic exactly when the text is equal, and 1000 exactly then.
        assert_eq!(e.provenance == Provenance::Deterministic, x.text_equal);
        assert_eq!(x.similarity_milli == 1000, x.text_equal);
        assert_eq!(x.text_equal, h.text_digest == b.text_digest);
        assert!(x.similarity_milli <= 1000);
        assert_eq!(e.scope, None);
        // Both clauses are of the same kind class, and the digests say whether
        // the texts are equal.
        assert!(e.provenance != Provenance::Inferred);
    }
}

#[test]
fn match_edges_come_after_the_in_clause_edges_in_the_order_of_the_edge_kinds() {
    let m = checked(&review_testkit::clause_matches());
    let ranks: Vec<u8> = m.edges.iter().map(|e| e.kind.rank()).collect();
    let mut sorted = ranks.clone();
    sorted.sort_unstable();
    assert_eq!(ranks, sorted);
    assert_eq!(ranks.last(), Some(&8));
    assert!(ranks.contains(&7));
    // The keys inside the kind: `from`, then `to`.
    let keys: Vec<(&str, &str)> = edges_of(&m, EdgeKind::ClauseMatches)
        .into_iter()
        .map(|e| (e.from.as_str(), e.to.as_str()))
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(keys, sorted);
}

// ---- the exact pass across files -------------------------------------------------------

#[test]
fn a_paragraph_that_leaves_one_file_and_arrives_in_one_other_is_a_moved_block_exact_pair() {
    let m = checked(&review_testkit::clause_matches());
    let all = pairs(&m);
    let across: Vec<&Got> = all.iter().filter(|g| g.head.0 != g.base.0).collect();
    assert_eq!(
        across,
        [&Got {
            head: (adr("0308-target.md"), 2),
            base: (adr("0307-source.md"), 2),
            via: ClauseVia::BlockExact,
            similarity_milli: 1000,
            text_equal: true,
            relation: ClauseRelation::Moved,
            ambiguous: false,
            provenance: Provenance::Deterministic,
        }]
    );
}

#[test]
fn a_paragraph_added_to_two_files_is_paired_with_neither_and_stays_added_and_removed() {
    let m = checked(&review_testkit::clause_matches());
    use DocState::{Added, Modified, Removed};
    use SpanSide::{New, Old};
    // `Owners rotate each quarter.` is unique on both sides: paired, `modified`.
    // `Escalate stalled work to the board.` leaves one file and arrives in two:
    // not unique, so it is one removed clause and two added ones.
    assert_eq!(
        nodes_in(&m, &adr("0307-source.md")),
        [(Old, 2, Modified), (Old, 4, Removed)]
    );
    assert_eq!(
        nodes_in(&m, &adr("0308-target.md")),
        [(New, 2, Modified), (New, 4, Added)]
    );
    assert_eq!(nodes_in(&m, &adr("0309-other.md")), [(New, 2, Added)]);
}

#[test]
fn the_exact_pass_reads_a_removed_paragraph_and_an_added_one_of_two_files_in_either_order() {
    // The added copy is in the file that sorts first: the pair does not depend
    // on the order of the files.
    for (from, to) in [("0802-a.md", "0803-b.md"), ("0803-b.md", "0802-a.md")] {
        let mut repo = review_testkit::RepoBuilder::new();
        repo.write(adr(from), b"# T\n\nOwners rotate each quarter.\n");
        repo.write(adr(to), b"# U\n");
        let base = repo.commit("base");
        repo.write(adr(from), b"# T\n");
        repo.write(adr(to), b"# U\n\nOwners rotate each quarter.\n");
        let head = repo.commit("head");
        let m = checked(&Scenario { repo, base, head });
        let all = pairs(&m);
        assert_eq!(all.len(), 1, "{from} to {to}");
        assert_eq!(all[0].head.0, adr(to));
        assert_eq!(all[0].base.0, adr(from));
        assert_eq!(all[0].relation, ClauseRelation::Moved);
    }
}

#[test]
fn a_copy_inserted_above_its_twin_is_a_pair_that_says_ambiguous() {
    // The head has `A` at the top and again after `X`: a pure insertion. No hunk
    // meets the base `A`. It pairs with a head `A` by order, and nothing tells
    // which of the two copies is the old one, so the pair says `ambiguous`.
    let mut repo = review_testkit::RepoBuilder::new();
    repo.write(adr("0900-twins.md"), b"X\n\nA\n");
    let base = repo.commit("base");
    repo.write(adr("0900-twins.md"), b"A\n\nX\n\nA\n");
    let head = repo.commit("head");
    let m = checked(&Scenario { repo, base, head });
    let all = pairs(&m);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].via, ClauseVia::BlockExact);
    assert!(all[0].text_equal);
    assert!(all[0].ambiguous, "{all:?}");
}

// ---- determinism --------------------------------------------------------------------------

#[test]
fn two_builds_of_the_scenario_are_the_same_bytes_and_the_pairs_are_not_empty() {
    let s = review_testkit::clause_matches();
    let (a, b) = (build(&s), build(&s));
    assert_eq!(a.to_json(), b.to_json());
    assert!(!edges_of(&a, EdgeKind::ClauseMatches).is_empty());
    let other = review_testkit::clause_matches();
    assert_ne!(s.repo.path(), other.repo.path());
    assert_eq!(
        build(&other).to_json(),
        a.to_json(),
        "the path does not matter"
    );
}

// ---- the hostile scenario -----------------------------------------------------------------

#[test]
fn the_files_over_a_bound_get_their_reason_and_keep_their_hunks() {
    let m = checked(&review_testkit::hostile_clause_matching());
    for (name, reason) in [
        // 100,000 paragraphs of one letter: the parse cancel stops it.
        ("0400-too-many.md", Reason::ParseBudgetExceeded),
        // 20,001 paragraphs: one over the clause cap.
        ("0405-over-the-cap.md", Reason::ClauseBudgetExceeded),
    ] {
        let path = adr(name);
        let index = m
            .files
            .iter()
            .position(|f| f.new_path.as_deref() == Some(path.as_str()))
            .expect("the file is listed");
        let reasons: Vec<Reason> = m
            .not_analyzed
            .iter()
            .filter(|n| n.file == index)
            .map(|n| n.reason)
            .collect();
        assert_eq!(reasons, [reason], "{name}");
        assert!(
            m.hunks.iter().any(|h| h.file == index && h.new_len > 0),
            "{name}"
        );
        assert!(clause_nodes(&m).iter().all(|n| n.path != path), "{name}");
    }
}

#[test]
fn the_hostile_scenario_ends_inside_the_caps_with_a_consistent_model() {
    let m = checked(&review_testkit::hostile_clause_matching());
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    let nodes = clause_nodes(&m).len();
    let edges =
        edges_of(&m, EdgeKind::InClause).len() + edges_of(&m, EdgeKind::ClauseMatches).len();
    assert!(nodes > 1_000, "a floor: {nodes} nodes");
    assert!(
        nodes <= 20_000 && edges <= 50_000,
        "{nodes} nodes, {edges} edges"
    );
    // Every pair is one to one: a clause is on at most one match edge.
    let mut ends: BTreeSet<&str> = BTreeSet::new();
    for e in edges_of(&m, EdgeKind::ClauseMatches) {
        assert!(ends.insert(&e.from), "a head clause in two pairs");
        assert!(ends.insert(&e.to), "a base clause in two pairs");
    }
    // The files that were read all have pairs, and none has a reason but the
    // first.
    for name in [
        "0401-identical.md",
        "0402-siblings.md",
        "0403-thousand.md",
        "0404-near.md",
    ] {
        let path = adr(name);
        assert!(
            clause_nodes(&m).iter().any(|n| n.path == path),
            "{name} has nodes"
        );
        assert!(
            m.not_analyzed.iter().all(|n| n.path != path),
            "{name} has no reason"
        );
    }
}

#[test]
fn the_hostile_scenario_is_the_same_bytes_on_every_build() {
    let s = review_testkit::hostile_clause_matching();
    assert_eq!(build(&s).to_json(), build(&s).to_json());
}
