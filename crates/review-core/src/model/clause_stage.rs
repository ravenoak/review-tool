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

/// The parse counters of the model: the stage charges its sides to them (R56).
pub(crate) struct Meters<'a> {
    pub parse_used: &'a mut u64,
    pub parse_spent: &'a mut bool,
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
    meters: Meters<'_>,
) -> ClauseGraph {
    let _ = (paths, hunks, files, opts, meters);
    ClauseGraph {
        reasons: inputs
            .iter()
            .map(|i| (i.file, Reason::ClauseBudgetExceeded))
            .collect(),
        ..ClauseGraph::default()
    }
}
