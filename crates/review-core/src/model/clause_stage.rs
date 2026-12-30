//! The clause stage (M3.1, Task 50): `clause` nodes and `in_clause` edges for
//! the changed governance Markdown files of a model.
//!
//! STUB. Every candidate file gets `clause_budget_exceeded` and no node, so the
//! tests that expect nodes fail closed.
#![allow(dead_code)]

use std::rc::Rc;

use super::governs::FilePaths;
use super::graph::{Edge, Node};
use super::{ModelFile, ModelHunk, Reason};
use crate::Options;

/// The most `clause` nodes in a model. Past it no more are made and
/// `graph.incomplete` says `clause_nodes`.
pub(crate) const MAX_CLAUSE_NODES: usize = 20_000;

/// The most `in_clause` edges in a model. Past it no more are made and
/// `graph.incomplete` says `clause_edges`.
pub(crate) const MAX_CLAUSE_EDGES: usize = 50_000;

#[cfg(test)]
thread_local! {
    /// The caps a test runs the stage with, on this thread, in place of
    /// `MAX_CLAUSE_NODES` and `MAX_CLAUSE_EDGES`: a test cannot afford the real
    /// ones for every case.
    pub(crate) static CLAUSE_NODES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_CLAUSE_NODES) };
    pub(crate) static CLAUSE_EDGES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_CLAUSE_EDGES) };
}

/// The most clause nodes, or what a test set.
pub(crate) fn clause_node_cap() -> usize {
    #[cfg(test)]
    return CLAUSE_NODES.with(|c| c.get());
    #[cfg(not(test))]
    MAX_CLAUSE_NODES
}

/// The most `in_clause` edges, or what a test set.
pub(crate) fn clause_edge_cap() -> usize {
    #[cfg(test)]
    return CLAUSE_EDGES.with(|c| c.get());
    #[cfg(not(test))]
    MAX_CLAUSE_EDGES
}

/// Whether a path names a Markdown file: it ends in `.md` or `.markdown`, with
/// ASCII case folded.
pub(crate) fn is_markdown_path(path: &[u8]) -> bool {
    [&b".md"[..], b".markdown"].iter().any(|ext| {
        path.len() >= ext.len() && path[path.len() - ext.len()..].eq_ignore_ascii_case(ext)
    })
}

/// A changed governance Markdown file, as the builder found it: its index, its
/// model hunks and the bytes of each side that exists.
pub(crate) struct MdFile {
    pub file: usize,
    /// The index in the model's hunks of the first hunk of the file, and how
    /// many it has.
    pub hunk_base: usize,
    pub hunk_len: usize,
    pub old: Option<Rc<Vec<u8>>>,
    pub new: Option<Rc<Vec<u8>>>,
}

/// Charges the sides of a Markdown file to the parse budget the tree-sitter
/// parses share (R56), in file order, before the stage reads anything. The old
/// side comes first and a side that is refused ends the file.
///
/// A side over the Markdown side cap is never parsed and costs no charge. A side
/// whose length does not fit what is left of `budget`, or any side once the
/// budget is spent, spends it and refuses the file, with no parse: every later
/// file is refused too. A side that fits is charged its length. An empty side
/// costs nothing, and is refused only when the budget was spent before it.
///
/// `lens` is the length of the old and of the new side, `None` for a side that
/// does not exist. The answer is the reason the file gets, if any.
///
/// STUB: refuses every file.
pub(crate) fn claim_parse_budget(
    lens: [Option<usize>; 2],
    budget: u64,
    used: &mut u64,
    spent: &mut bool,
) -> Option<Reason> {
    let _ = (lens, budget, used, spent);
    Some(Reason::ParseBudgetExceeded)
}

/// What the stage made.
#[derive(Default)]
pub(crate) struct ClauseGraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// `graph.incomplete` codes: `clause_nodes`, `clause_edges`.
    pub incomplete: Vec<&'static str>,
    /// The files that have no clause nodes and why, as (file index, reason).
    pub reasons: Vec<(usize, Reason)>,
}

pub(crate) fn clause_graph(
    inputs: &[MdFile],
    paths: &[FilePaths],
    hunks: &[ModelHunk],
    files: &[ModelFile],
    opts: &Options,
) -> ClauseGraph {
    let _ = (paths, hunks, files, opts);
    ClauseGraph {
        reasons: inputs
            .iter()
            .map(|i| (i.file, Reason::ClauseBudgetExceeded))
            .collect(),
        ..ClauseGraph::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::graph::{EdgeKind, NodeKind};
    use crate::model::markdown::MAX_MARKDOWN_SIDE_BYTES;
    use crate::{Model, Options, build_model};
    use review_testkit::{RepoBuilder, Scenario, governance_clauses};

    const CAP: usize = MAX_MARKDOWN_SIDE_BYTES;

    // ---- the gate on the path --------------------------------------------------

    #[test]
    fn markdown_paths_end_in_md_or_markdown_with_the_case_folded() {
        for (path, yes) in [
            ("a.md", true),
            ("docs/adr/0001-x.MD", true),
            ("a.Md", true),
            ("a.markdown", true),
            ("a.MARKDOWN", true),
            (".md", true),
            ("md", false),
            ("a.mdx", false),
            ("a.md.txt", false),
            ("a.markdow", false),
            ("a.mkd", false),
            ("amd", false),
            ("a.m", false),
            ("", false),
        ] {
            assert_eq!(is_markdown_path(path.as_bytes()), yes, "{path:?}");
        }
        // Bytes that are not UTF-8 do not matter: the name is read as bytes.
        assert!(is_markdown_path(b"\xff\xfe/a.md"));
        assert!(!is_markdown_path(b"a.md\xff"));
    }

    // ---- the charge against the parse budget (R56) -----------------------------

    /// `claim_parse_budget` on fresh counters, or on `(used, spent)`.
    fn claim(
        lens: [Option<usize>; 2],
        budget: u64,
        start: (u64, bool),
    ) -> (Option<Reason>, u64, bool) {
        let (mut used, mut spent) = start;
        let got = claim_parse_budget(lens, budget, &mut used, &mut spent);
        (got, used, spent)
    }

    #[test]
    fn two_sides_that_fit_are_charged_their_lengths() {
        assert_eq!(
            claim([Some(10), Some(20)], 30, (0, false)),
            (None, 30, false)
        );
        assert_eq!(
            claim([Some(10), Some(20)], 40, (5, false)),
            (None, 35, false)
        );
        assert_eq!(claim([None, Some(20)], 20, (0, false)), (None, 20, false));
        assert_eq!(claim([Some(10), None], 10, (0, false)), (None, 10, false));
        assert_eq!(claim([None, None], 0, (0, false)), (None, 0, false));
    }

    #[test]
    fn a_side_that_does_not_fit_refuses_the_file_and_spends_the_budget() {
        // The old side was charged before the new side was refused, as for tree-sitter.
        assert_eq!(
            claim([Some(10), Some(20)], 29, (0, false)),
            (Some(Reason::ParseBudgetExceeded), 10, true)
        );
        // The old side itself does not fit: no charge.
        assert_eq!(
            claim([Some(10), Some(2)], 9, (0, false)),
            (Some(Reason::ParseBudgetExceeded), 0, true)
        );
        assert_eq!(
            claim([None, Some(21)], 20, (0, false)),
            (Some(Reason::ParseBudgetExceeded), 0, true)
        );
    }

    #[test]
    fn a_spent_budget_refuses_every_later_file_even_an_empty_one() {
        for lens in [[Some(1), None], [None, Some(1)], [Some(0), Some(0)]] {
            assert_eq!(
                claim(lens, 1_000_000, (0, true)),
                (Some(Reason::ParseBudgetExceeded), 0, true),
                "{lens:?}"
            );
        }
    }

    #[test]
    fn an_empty_side_costs_nothing_while_the_budget_is_not_spent() {
        assert_eq!(claim([Some(0), Some(0)], 0, (0, false)), (None, 0, false));
        assert_eq!(claim([Some(0), Some(7)], 7, (0, false)), (None, 7, false));
        // Used up exactly, not spent: an empty side still fits.
        assert_eq!(claim([Some(0), None], 10, (10, false)), (None, 10, false));
        assert_eq!(
            claim([Some(1), None], 10, (10, false)),
            (Some(Reason::ParseBudgetExceeded), 10, true)
        );
    }

    #[test]
    fn a_side_over_the_side_cap_is_refused_with_no_charge_and_no_spend() {
        assert_eq!(
            claim([Some(CAP + 1), Some(1)], u64::MAX, (0, false)),
            (Some(Reason::ParseBudgetExceeded), 0, false)
        );
        // An old side that fit stays charged; the new side over the cap is not.
        assert_eq!(
            claim([Some(5), Some(CAP + 1)], u64::MAX, (0, false)),
            (Some(Reason::ParseBudgetExceeded), 5, false)
        );
        // Exactly the cap is a side that is parsed.
        assert_eq!(
            claim([Some(CAP), None], CAP as u64, (0, false)),
            (None, CAP as u64, false)
        );
    }

    #[test]
    fn the_charge_cannot_overflow() {
        assert_eq!(
            claim([Some(10), None], u64::MAX, (u64::MAX - 5, false)),
            (Some(Reason::ParseBudgetExceeded), u64::MAX - 5, true)
        );
    }

    // ---- the model-wide caps ---------------------------------------------------

    fn build(s: &Scenario) -> Model {
        build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
            .unwrap_or_else(|e| panic!("build_model: {e}"))
    }

    fn counts(m: &Model) -> (usize, usize) {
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

    fn with_caps<T>(nodes: usize, edges: usize, f: impl FnOnce() -> T) -> T {
        CLAUSE_NODES.with(|c| c.set(nodes));
        CLAUSE_EDGES.with(|c| c.set(edges));
        let out = f();
        CLAUSE_NODES.with(|c| c.set(MAX_CLAUSE_NODES));
        CLAUSE_EDGES.with(|c| c.set(MAX_CLAUSE_EDGES));
        out
    }

    fn has(m: &Model, code: &str) -> bool {
        m.graph.incomplete.iter().any(|c| c == code)
    }

    #[test]
    fn the_real_caps_are_20000_nodes_and_50000_edges() {
        assert_eq!((MAX_CLAUSE_NODES, MAX_CLAUSE_EDGES), (20_000, 50_000));
        assert_eq!((clause_node_cap(), clause_edge_cap()), (20_000, 50_000));
    }

    #[test]
    fn a_model_inside_the_caps_has_no_incomplete_code() {
        let m = build(&governance_clauses());
        assert_eq!(counts(&m), (16, 16));
        assert!(!has(&m, "clause_nodes") && !has(&m, "clause_edges"));
    }

    #[test]
    fn past_the_node_cap_the_stage_stops_and_says_clause_nodes() {
        let s = governance_clauses();
        for cap in [0, 1, 3, 15] {
            let m = with_caps(cap, 50_000, || build(&s));
            let (nodes, edges) = counts(&m);
            assert_eq!(nodes, cap, "cap {cap}");
            assert_eq!(edges, cap, "each node keeps its one edge, cap {cap}");
            assert!(has(&m, "clause_nodes"), "cap {cap}");
            assert!(!has(&m, "clause_edges"), "cap {cap}");
        }
        // Exactly the number of clauses is no excess.
        let m = with_caps(16, 50_000, || build(&s));
        assert_eq!(counts(&m), (16, 16));
        assert!(!has(&m, "clause_nodes"));
    }

    #[test]
    fn past_the_edge_cap_the_stage_stops_and_says_clause_edges() {
        let s = governance_clauses();
        for cap in [0, 1, 3, 15] {
            let m = with_caps(20_000, cap, || build(&s));
            let (nodes, edges) = counts(&m);
            assert_eq!((nodes, edges), (cap, cap), "cap {cap}");
            assert!(has(&m, "clause_edges"), "cap {cap}");
            assert!(!has(&m, "clause_nodes"), "cap {cap}");
        }
        let m = with_caps(20_000, 16, || build(&s));
        assert_eq!(counts(&m), (16, 16));
        assert!(!has(&m, "clause_edges"));
    }

    /// A node is made with all its edges or not at all.
    #[test]
    fn a_node_that_would_pass_the_edge_cap_with_its_edges_is_not_made() {
        let block = |a: &str, e: &str| {
            format!("# Notes\n\n```\n{a}\nline b\nline c\nline d\n{e}\n```\n").into_bytes()
        };
        let mut repo = RepoBuilder::new();
        repo.write("docs/adr/0500-block.md", &block("line a", "line e"));
        let base = repo.commit("base");
        repo.write("docs/adr/0500-block.md", &block("line A", "line E"));
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        assert_eq!(counts(&build(&s)), (2, 4));
        let m = with_caps(20_000, 4, || build(&s));
        assert_eq!(counts(&m), (2, 4));
        assert!(!has(&m, "clause_edges"));
        // The first node has two edges and fits; the second needs two and has one left.
        let m = with_caps(20_000, 3, || build(&s));
        assert_eq!(counts(&m), (1, 2));
        assert!(has(&m, "clause_edges"));
    }

    #[test]
    fn two_builds_of_one_scenario_are_the_same_bytes() {
        let s = governance_clauses();
        assert_eq!(build(&s).to_json(), build(&s).to_json());
    }
}
