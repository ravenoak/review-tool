//! The graph checks of the verifier (ADR 0017, ADR 0024, R74).
//!
//! `check_graph` reads the model alone. It runs before any blob is read, and
//! it reads every count before it walks or allocates for what the count
//! measures: edges, nodes (clause nodes and their bytes among them), the entries
//! of `graph.incomplete`, and the spans of an edge. The model is hostile, so a list that is longer than the engine
//! could have made is refused by its length. `check_graph_bytes` is the one
//! check that reads blobs (`graph_move_bytes`, the range and the id of a symbol,
//! `graph_uses_text`), and it runs after the per-file checks of step 4, so the
//! hunks its spans lie in were validated against the same blobs. It reads each
//! side of a file once for all three.
//!
//! Whether an edge or a node should exist, and `graph.incomplete`, are the
//! recompute's to say. So are the ordinal in a symbol id (the check tries the
//! ordinals the text allows, within a budget of hashes), the lines a definition
//! really has, and whether a line that holds the name of a symbol is a use of it.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use sha2::{Digest, Sha256};

use super::*;
use crate::changes::MAX_PATH_BYTES;
use crate::escape_text;
use crate::model::ContentKind;
use crate::model::clause_match::kinds_pair;
use crate::model::clause_stage::{
    MAX_CLAUSE_BYTES, MAX_CLAUSE_EDGES, MAX_CLAUSE_NODES, MAX_MODALS, is_markdown_path, meeting,
    node_bytes, side_range,
};
use crate::model::clauses::{
    MAX_HEADING_BYTES, MAX_HEADING_DEPTH, MAX_HEADING_ESCAPED_BYTES, shown_heading,
};
use crate::model::cohort_id;
use crate::model::governs::MAX_DOCS_PER_HUNK;
use crate::model::graph::{
    ClauseFields, ClauseRelation, ClauseVia, DocState, Edge, EdgeKind, Language, MAX_COVERS_EDGES,
    MAX_COVERS_PER_HUNK, MAX_NAME_BYTES, MAX_SYMBOL_EDGES, MAX_SYMBOL_NODES, MAX_TEST_NODES, Node,
    NodeKind, Provenance, Span, SpanSide, SymKind, SymbolFields, TEST_LINKS_CHECKED,
    TEST_LINKS_INCOMPLETE, TestKind, Wording, WordingClass, WordingRule, doc_id,
    provenance_allowed, span_side, symbol_id, test_id,
};
use crate::model::items::{MAX_EVIDENCE_ITEMS, MAX_MOVE_ITEMS, trimmed_lines};
use crate::model::lexicon::{ENTRIES, match_entry};
use crate::model::markdown::{BlockKind, MAX_MARKDOWN_SIDE_BYTES};
use crate::model::uses::{MAX_EDGES_PER_NODE_DIR, MAX_EVIDENCE_SITES};
use crate::model::whitespace::line_starts;
use crate::model::wording::MAX_SIGNALS;

/// The codes `graph.incomplete` may hold (R73, R81, R87, R96), in order. Whether
/// a code should be there is the recompute's to say.
const KNOWN_INCOMPLETE: [&str; 21] = [
    "bad_object",
    "clause_bytes",
    "clause_edges",
    "clause_nodes",
    "dir_entries",
    "docs_per_hunk",
    "move_items",
    "symbols_links",
    "symbols_names",
    "symbols_nodes",
    "symbols_walk",
    "test_link_edges",
    "uses_bytes",
    "uses_candidates",
    "uses_edges",
    "uses_edges_per_node",
    "uses_files",
    "uses_parse_budget",
    "uses_paths",
    "uses_records",
    "uses_unparsed",
];

/// Most spans of one edge: two for each of at most 32 item pairs (R69).
const MAX_SPANS: usize = 2 * MAX_EVIDENCE_ITEMS;

/// Most edges for a model (R74), worked out from the hunks the model holds, which
/// step 1 has bounded, and not from `max_hunks`: that counts line hunks only,
/// and a hunk of no lines (a file past the limit, a binary, a symlink) is a
/// hunk too.
///
/// - Each hunk has at most one group edge from it: a hunk is a member of one
///   group, or a deviant of the largest one (R70).
/// - Each hunk has at most `MAX_DOCS_PER_HUNK` `governs` edges to it (R72).
/// - A `moved_from` edge has at least one item pair, and each pair is a removed
///   item, of two lines or more, inside the old range of the hunk it is `from`,
///   and no two items share a line. So the edges from a hunk are at most half
///   its old lines, and the edges in all are at most `MAX_PAIRS`.
/// - A `defines` edge is one (hunk, symbol node) pair, so there are at most
///   hunks times symbol nodes of them, and the engine keeps at most
///   `MAX_SYMBOL_EDGES` (R77).
/// - A `uses` edge leaves a symbol node and a node has at most
///   `MAX_EDGES_PER_NODE_DIR` of them (R78), so there are at most that many for
///   each symbol node, and the engine keeps at most `MAX_SYMBOL_EDGES` of
///   `defines` and `uses` together. The bound is the sum of the two bounds: the
///   count of each kind is read in the loop.
/// - A `likely_covers` edge runs into a hunk and a hunk has at most
///   `MAX_COVERS_PER_HUNK` of them, and the engine keeps at most
///   `MAX_COVERS_EDGES` (R82). The term is worked out from the hunks, so it is
///   read before any node or edge.
fn edge_cap(model: &Model) -> usize {
    let symbols = model
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::ChangedSymbol | NodeKind::AffectedSymbol))
        .count();
    let defines = symbols
        .saturating_mul(model.hunks.len())
        .min(MAX_SYMBOL_EDGES);
    let uses = symbols
        .saturating_mul(MAX_EDGES_PER_NODE_DIR)
        .min(MAX_SYMBOL_EDGES);
    let moves = model
        .hunks
        .iter()
        .fold(0usize, |sum, h| sum.saturating_add(h.old_len / 2))
        .min(MAX_PAIRS);
    model
        .hunks
        .len()
        .saturating_mul(1 + MAX_DOCS_PER_HUNK)
        .saturating_add(moves)
        .saturating_add(defines)
        .saturating_add(uses)
        .saturating_add(
            model
                .hunks
                .len()
                .saturating_mul(MAX_COVERS_PER_HUNK)
                .min(MAX_COVERS_EDGES),
        )
}

/// Most item pairs of all `moved_from` edges together: each pair spends two of
/// the `MAX_MOVE_ITEMS` items the engine keeps (R71).
const MAX_PAIRS: usize = MAX_MOVE_ITEMS / 2;

/// The order of edges (R68): kind rank, `from`, `to`.
fn edge_key(e: &Edge) -> (u8, &str, &str) {
    (e.kind.rank(), &e.from, &e.to)
}

/// The lines of a hunk on a side: start and count.
fn range(h: &ModelHunk, side: SpanSide) -> (usize, usize) {
    match side {
        SpanSide::Old => (h.old_start, h.old_len),
        SpanSide::New => (h.new_start, h.new_len),
    }
}

/// Whether the span lies inside the hunk, on its own side. No arithmetic can
/// wrap: a sum that overflows is outside.
fn inside(s: &Span, h: &ModelHunk) -> bool {
    let (start, len) = range(h, s.side);
    s.file == h.file
        && s.start >= start
        && matches!(
            (s.start.checked_add(s.len), start.checked_add(len)),
            (Some(span_end), Some(hunk_end)) if span_end <= hunk_end
        )
}

/// The checks that read the model alone: `graph_order`, `graph_self_edge`,
/// `graph_provenance`, `graph_endpoint`, `graph_span`, `graph_edge_count`,
/// `graph_doc`, `graph_symbol`, `graph_test_node`, `graph_clause` and `graph_match`.
/// `graph_test_links` is `check_test_links`, which runs after the checks of the files.
///
/// Linear in the nodes, the edges and their spans, each of which is bounded
/// before it is walked. The work holds no allocation sized by a model value but
/// one flag for each node and two lookups over the hunks and files already in
/// memory.
pub(super) fn check_graph(model: &Model) -> Result<(), Error> {
    let (nodes, edges) = (&model.nodes, &model.edges);

    // Counts first. No model has more nodes than twice the cap of a symbol kind,
    // the test nodes (R82), the clause nodes (R96) and the docs that its hunks
    // allow (R72, R77): the length alone refuses the rest, before any node is
    // read, even to be counted.
    let most = (2 * MAX_SYMBOL_NODES)
        .saturating_add(MAX_TEST_NODES)
        .saturating_add(MAX_CLAUSE_NODES)
        .saturating_add(model.hunks.len().saturating_mul(MAX_DOCS_PER_HUNK));
    if nodes.len() > most {
        return Err(fail(
            "graph_doc",
            format!("{} nodes, at most {most}", nodes.len()),
        ));
    }
    let cap = edge_cap(model);
    // The `in_clause` edges have a cap of their own (R96), and `cap` is for the
    // other kinds. The length alone is refused first, so no kind is read for a
    // list that no model could hold.
    let (both, only) = (cap.saturating_add(MAX_CLAUSE_EDGES), edges.len());
    if only > both {
        return Err(fail("graph_span", format!("{only} edges, at most {both}")));
    }
    let clause_edges = edges
        .iter()
        .filter(|e| e.kind == EdgeKind::InClause)
        .count();
    if clause_edges > MAX_CLAUSE_EDGES {
        return Err(fail(
            "graph_clause",
            format!("{clause_edges} in_clause edges, at most {MAX_CLAUSE_EDGES}"),
        ));
    }
    // The `clause_matches` edges (M3.2) share that cap: the stage counts both
    // kinds against 50,000 (`clause_edges`).
    let match_edges = edges
        .iter()
        .filter(|e| e.kind == EdgeKind::ClauseMatches)
        .count();
    let clause_both = clause_edges.saturating_add(match_edges);
    if clause_both > MAX_CLAUSE_EDGES {
        return Err(fail(
            "graph_clause",
            format!("{clause_both} in_clause and clause_matches edges, at most {MAX_CLAUSE_EDGES}"),
        ));
    }
    if only - clause_both > cap {
        return Err(fail("graph_span", format!("{only} edges, at most {cap}")));
    }
    // No more symbol nodes of a kind than the engine makes (R77), counted before
    // any node is read: there is one pass over the nodes, none of which is
    // decoded.
    let (mut changed, mut affected, mut tests, mut clauses) = (0usize, 0usize, 0usize, 0usize);
    for (i, n) in nodes.iter().enumerate() {
        // Only a clause node has `clause` fields, and it has no `symbol` fields
        // (R99). Checked here, before any count of the bytes of the clause
        // fields, so that a node of another kind cannot carry what the byte
        // budget would have counted.
        if n.kind == NodeKind::Clause {
            if n.clause.is_none() || n.symbol.is_some() {
                return Err(fail("graph_clause", format!("node {i}: clause fields")));
            }
            if let Some(w) = n.clause.as_ref().and_then(|c| c.wording.as_ref()) {
                check_wording_counts(i, w)?;
            }
        } else if n.clause.is_some() {
            return Err(fail(
                "graph_clause",
                format!("node {i}: clause fields on a node that is not a clause"),
            ));
        }
        match n.kind {
            NodeKind::ChangedSymbol => changed += 1,
            NodeKind::AffectedSymbol => affected += 1,
            NodeKind::Test => tests += 1,
            NodeKind::Clause => clauses += 1,
            NodeKind::Doc => {}
        }
    }
    // The test nodes too (R82, R86): at most `MAX_TEST_NODES`, counted before any
    // node is decoded.
    if tests > MAX_TEST_NODES {
        return Err(fail(
            "graph_test_node",
            format!("{tests} test nodes, at most {MAX_TEST_NODES}"),
        ));
    }
    // The clause nodes, and the bytes of the values each grows with (its path,
    // its headings and the names in its `containers`, as `node_bytes` counts
    // them), counted before any node is decoded (R96). The bytes are the length
    // of strings and lists that are in memory already: nothing is decoded,
    // hashed or allocated.
    if clauses > MAX_CLAUSE_NODES {
        return Err(fail(
            "graph_clause",
            format!("{clauses} clause nodes, at most {MAX_CLAUSE_NODES}"),
        ));
    }
    let bytes = nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Clause)
        .fold(0usize, |sum, n| sum.saturating_add(node_bytes(n)));
    if bytes > MAX_CLAUSE_BYTES {
        return Err(fail(
            "graph_clause",
            format!("{bytes} bytes of paths, headings and containers, at most {MAX_CLAUSE_BYTES}"),
        ));
    }
    // The `clause_matches` edges, counted before any edge is read (M3.2). A match
    // takes a head clause and a base clause that no other match takes, so a model
    // holds at most half as many matches as clause nodes. `match_edges` is bounded
    // by the shared cap above.
    if match_edges.saturating_mul(2) > clauses {
        return Err(fail(
            "graph_match",
            format!(
                "{match_edges} clause_matches edges for {clauses} clause nodes, at most half as many"
            ),
        ));
    }
    for (count, what) in [(changed, "changed_symbol"), (affected, "affected_symbol")] {
        if count > MAX_SYMBOL_NODES {
            return Err(fail(
                "graph_symbol",
                format!("{count} {what} nodes, at most {MAX_SYMBOL_NODES}"),
            ));
        }
    }
    // A node exists only if an edge uses it (R72), so there are no more nodes
    // than edges.
    if nodes.len() > edges.len() {
        return Err(fail(
            "graph_doc",
            format!("{} nodes, {} edges", nodes.len(), edges.len()),
        ));
    }
    let incomplete = &model.graph.incomplete;
    if incomplete.len() > KNOWN_INCOMPLETE.len() {
        return Err(fail(
            "graph_order",
            format!("incomplete, {} entries", incomplete.len()),
        ));
    }

    // At most `MAX_EDGES_PER_NODE_DIR` `uses` edges out of a node and into a
    // node (R78, R80), counted before any other walk of the edges. The maps hold
    // at most one entry for each edge, which the cap above has bounded.
    let (mut out_of, mut into): (HashMap<&str, usize>, HashMap<&str, usize>) =
        (HashMap::new(), HashMap::new());
    for e in edges.iter().filter(|e| e.kind == EdgeKind::Uses) {
        for (counts, what, id) in [
            (&mut out_of, "from a node", &e.from),
            (&mut into, "to a node", &e.to),
        ] {
            let n = counts.entry(id.as_str()).or_insert(0);
            *n += 1;
            if *n > MAX_EDGES_PER_NODE_DIR {
                return Err(fail(
                    "graph_edge_count",
                    format!("{n} uses edges {what}, at most {MAX_EDGES_PER_NODE_DIR}"),
                ));
            }
        }
    }

    // At most `MAX_COVERS_PER_HUNK` `likely_covers` edges into a hunk (R82,
    // R86), counted before any other walk of the edges, on the same terms: the
    // map holds at most one entry for each edge.
    let mut covers: HashMap<&str, usize> = HashMap::new();
    for e in edges.iter().filter(|e| e.kind == EdgeKind::LikelyCovers) {
        let n = covers.entry(e.to.as_str()).or_insert(0);
        *n += 1;
        if *n > MAX_COVERS_PER_HUNK {
            return Err(fail(
                "graph_edge_count",
                format!("{n} likely_covers edges to a hunk, at most {MAX_COVERS_PER_HUNK}"),
            ));
        }
    }

    // Order: strictly increasing, which is sorted and without repeats.
    if !incomplete.windows(2).all(|w| w[0] < w[1])
        || !incomplete
            .iter()
            .all(|c| KNOWN_INCOMPLETE.contains(&c.as_str()))
    {
        return Err(fail("graph_order", "incomplete"));
    }
    if let Some(i) = nodes
        .windows(2)
        .position(|w| (w[0].kind, &w[0].id) >= (w[1].kind, &w[1].id))
    {
        return Err(fail("graph_order", format!("node {}", i + 1)));
    }
    if let Some(i) = edges
        .windows(2)
        .position(|w| edge_key(&w[0]) >= edge_key(&w[1]))
    {
        return Err(fail("graph_order", format!("edge {}", i + 1)));
    }

    // Lookups over what is in memory already. Hunk ids are unique (step 1).
    let hunks: HashMap<&str, &ModelHunk> = model.hunks.iter().map(|h| (h.id.as_str(), h)).collect();
    let node_at: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let mut used = vec![false; nodes.len()];
    let mut pairs = 0usize;

    for (i, e) in edges.iter().enumerate() {
        // The length of the evidence, before a span of it is read. A `uses`
        // edge shows at most one span for each of 32 sites (R78).
        let spans = e.evidence.len();
        let uses = e.kind == EdgeKind::Uses;
        let most = if uses { MAX_EVIDENCE_SITES } else { MAX_SPANS };
        if spans > most {
            return Err(fail(
                "graph_span",
                format!("edge {i}: {spans} spans, at most {most}"),
            ));
        }
        if e.from == e.to {
            return Err(fail("graph_self_edge", format!("edge {i}")));
        }
        if !provenance_allowed(e.kind, e.provenance) {
            return Err(fail("graph_provenance", format!("edge {i}")));
        }

        // Endpoints: hunk to hunk, except that `governs` is from a doc node,
        // `defines` is from a hunk to a changed symbol, `uses` is from a
        // changed or an affected symbol to a changed symbol and `likely_covers`
        // is from a test node to a hunk. A test node is an endpoint of no other
        // kind. `scope` belongs to `governs` alone.
        let governs = e.kind == EdgeKind::Governs;
        let defines = e.kind == EdgeKind::Defines;
        let likely = e.kind == EdgeKind::LikelyCovers;
        // `in_clause` runs from a hunk to a clause node (R96).
        let in_clause = e.kind == EdgeKind::InClause;
        // `clause_matches` runs between two clause nodes, head to base (M3.2).
        // Its other rules (the sides, the span, the score) are `graph_match`'s.
        let clause_match = e.kind == EdgeKind::ClauseMatches;
        if e.scope.is_some() != governs {
            return Err(fail("graph_endpoint", format!("edge {i}: scope")));
        }
        // `matched` belongs to `clause_matches` alone, and that kind has it.
        if e.matched.is_some() != clause_match {
            return Err(fail("graph_endpoint", format!("edge {i}: matched")));
        }
        // A node of one of the kinds the edge needs, and it is used.
        let mut node_of = |id: &str, kinds: &[NodeKind], what: &str| match node_at
            .get(id)
            .filter(|&&n| kinds.contains(&nodes[n].kind))
        {
            Some(&n) => {
                used[n] = true;
                Ok(())
            }
            None => Err(fail("graph_endpoint", format!("edge {i}: {what}"))),
        };
        let from_hunk = if governs {
            node_of(&e.from, &[NodeKind::Doc], "from")?;
            None
        } else if clause_match {
            node_of(&e.from, &[NodeKind::Clause], "from")?;
            None
        } else if uses {
            node_of(
                &e.from,
                &[NodeKind::ChangedSymbol, NodeKind::AffectedSymbol],
                "from",
            )?;
            None
        } else if likely {
            node_of(&e.from, &[NodeKind::Test], "from")?;
            None
        } else {
            let Some(&h) = hunks.get(e.from.as_str()) else {
                return Err(fail("graph_endpoint", format!("edge {i}: from")));
            };
            Some(h)
        };
        let to_hunk = if defines || uses {
            node_of(&e.to, &[NodeKind::ChangedSymbol], "to")?;
            None
        } else if in_clause || clause_match {
            node_of(&e.to, &[NodeKind::Clause], "to")?;
            None
        } else {
            let Some(&h) = hunks.get(e.to.as_str()) else {
                return Err(fail("graph_endpoint", format!("edge {i}: to")));
            };
            Some(h)
        };

        // Evidence of a `uses` edge: one one-line span on the new side of a
        // changed file for each of at most 32 sites, and no more than the total.
        // A site in an unchanged file has no span, so none is fine. The exact
        // line is the recompute's to say.
        if uses {
            if e.evidence_total == 0 || spans > e.evidence_total {
                return Err(fail(
                    "graph_span",
                    format!("edge {i}: {spans} spans, total {}", e.evidence_total),
                ));
            }
            for (j, s) in e.evidence.iter().enumerate() {
                let fits = s.side == SpanSide::New
                    && s.len == 1
                    && model
                        .files
                        .get(s.file)
                        .is_some_and(|f| f.new_path_bytes_hex.is_some());
                if !fits {
                    return Err(fail("graph_span", format!("edge {i}, span {j}: use site")));
                }
            }
            continue;
        }

        // A `likely_covers` edge shows the one span of the hunk it runs into, and
        // its total is one (R82, R86).
        if likely && (spans != 1 || e.evidence_total != 1) {
            return Err(fail(
                "graph_span",
                format!(
                    "edge {i}: likely_covers has {spans} spans, total {}, wants one of one",
                    e.evidence_total
                ),
            ));
        }

        // An `in_clause` edge shows the one span of its clause, which may reach
        // past the hunk, so it is not held inside the hunk here. `check_clauses`
        // holds it to the span of the node and the hunk to the node's file.
        if in_clause || clause_match {
            continue;
        }

        // Evidence.
        let moved = e.kind == EdgeKind::MovedFrom;
        if spans == 0 || (moved && spans % 2 != 0) {
            return Err(fail("graph_span", format!("edge {i}: {spans} spans")));
        }
        let items = if moved { spans / 2 } else { spans };
        if e.evidence_total < items {
            return Err(fail("graph_span", format!("edge {i}: evidence_total")));
        }
        if moved {
            pairs = pairs.saturating_add(e.evidence_total);
            if pairs > MAX_PAIRS {
                return Err(fail("graph_span", format!("edge {i}: item pairs")));
            }
        }
        for (j, s) in e.evidence.iter().enumerate() {
            let bad = |what: &str| fail("graph_span", format!("edge {i}, span {j}: {what}"));
            let Some(file) = model.files.get(s.file) else {
                return Err(bad("file"));
            };
            let has_side = match s.side {
                SpanSide::Old => file.old_path_bytes_hex.is_some(),
                SpanSide::New => file.new_path_bytes_hex.is_some(),
            };
            if !has_side {
                return Err(bad("side"));
            }
            let fits = if moved {
                // Old span in the hunk it moved from, new span in the hunk it
                // moved to, each of at least two lines (R71).
                let (side, hunk) = if j % 2 == 0 {
                    (SpanSide::Old, from_hunk)
                } else {
                    (SpanSide::New, to_hunk)
                };
                s.side == side && s.len >= 2 && hunk.is_some_and(|h| inside(s, h))
            } else {
                // Inside one of the two hunks, on the side `span_side` gives
                // that hunk: the engine's own function (R70, R72).
                let on =
                    |h: &ModelHunk| inside(s, h) && s.side == span_side(h, model.files.get(h.file));
                from_hunk.is_some_and(on) || to_hunk.is_some_and(on)
            };
            if !fits {
                return Err(bad("outside its hunk"));
            }
        }
    }

    check_docs(model, &used)?;
    check_clauses(model, &used)?;
    check_matches(model, &node_at)?;
    check_wording(model, &node_at)
}

/// Whether `s` is `len` lowercase hex digits.
fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `graph_clause` (R99), from the model alone. `check_graph` has counted the
/// clause nodes, their bytes and the `in_clause` edges against their caps before
/// it reads any of them, and the loop over the edges has put each `in_clause`
/// edge between a hunk and a clause node and marked the node used. What is left:
///
/// - Each node: its fields (`clause`, and no `symbol`), an edge (an `in_clause`
///   edge, or a `clause_matches` edge for a partner that meets no hunk, M3.2),
///   an id of 64 lowercase hex digits, a `state` that follows its `side`
///   (`added` on the new side, `removed` on the old; `modified` for an end of a
///   `clause_matches` edge and for no other clause), a byte range that does not wrap, the path
///   as hex bounded before it is decoded and its text the escape of the bytes
///   (I3), at most six headings, each hex of at most 256 bytes bounded before it
///   is decoded, valid UTF-8, whose text is what `shown_heading` makes of it (the
///   one code path of the stage), `heading_cut` only where an entry could have
///   been cut, at most as many containers as a side has bytes, a text digest of
///   64 lowercase hex digits, and a span in a file whose path on that side is
///   the node's, and a file whose display path (the new path, or the old one for
///   a deleted file) ends in `.md` or `.markdown`.
/// - Each edge: the hunk is in the file of the clause, the evidence is the one
///   span of the clause and the total is one, and the range of the hunk on the
///   side of the span meets it, by the rule of the stage (`meeting`: a hunk with
///   no lines on that side meets nothing).
///
/// That the file is of content kind `governance` is `check_clause_kinds`'s: the
/// kind of a hunk is only vouched for by `check_classification`, and the check
/// reads it after that.
///
/// The order and the repeats of nodes and edges are `graph_order`'s: with edges
/// strictly sorted and each from a hunk of the file of its clause, a clause has at
/// most as many edges as its file has hunks. What the checks cannot know is the
/// recompute's: the id (the digests of the text and the occurrence are not all in
/// the model), the digest, the kind and containers, `heading_cut` where it is
/// absent, and whether a clause or an edge should exist. The lines of the span
/// against the bytes of the file need the blob: `check_graph_bytes`.
///
/// The work is linear in the nodes and edges, which are counted already, and each
/// decode is bounded by a field's own cap.
fn check_clauses(model: &Model, used: &[bool]) -> Result<(), Error> {
    let nodes = &model.nodes;
    if !nodes.iter().any(|n| n.kind == NodeKind::Clause) {
        return Ok(());
    }
    // The ends of the `clause_matches` edges. The edges are bounded already, and
    // the set holds at most two entries for each.
    let paired: HashSet<&str> = model
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::ClauseMatches)
        .flat_map(|e| [e.from.as_str(), e.to.as_str()])
        .collect();
    for (i, n) in nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.kind == NodeKind::Clause)
    {
        let bad = |what: &str| fail("graph_clause", format!("node {i}: {what}"));
        let (Some(c), None) = (n.clause.as_ref(), n.symbol.as_ref()) else {
            return Err(bad("clause fields"));
        };
        if !used.get(i).copied().unwrap_or(false) {
            return Err(bad("no edge"));
        }
        if !is_lower_hex(&n.id, 64) {
            return Err(bad("id"));
        }
        if c.side != c.span.side {
            return Err(bad("side"));
        }
        // An end of a `clause_matches` edge is `modified`, on either side, and
        // no other clause is (M3.2). The side rule is the one of an unpaired
        // clause.
        let fits = if paired.contains(n.id.as_str()) {
            n.state == DocState::Modified
        } else {
            matches!(
                (n.state, c.side),
                (DocState::Added, SpanSide::New) | (DocState::Removed, SpanSide::Old)
            )
        };
        if !fits {
            return Err(bad("state"));
        }
        if c.byte_start.checked_add(c.byte_len).is_none() {
            return Err(bad("byte range"));
        }
        if n.path_bytes_hex.len() > 2 * MAX_PATH_BYTES {
            return Err(bad("path_bytes_hex"));
        }
        let Some(path) = unhex(&n.path_bytes_hex).filter(|b| !b.is_empty()) else {
            return Err(bad("path_bytes_hex"));
        };
        if n.path != escape_text(&path) {
            return Err(bad("path"));
        }
        check_headings(c).map_err(|what| bad(&what))?;
        if c.containers.len() > MAX_MARKDOWN_SIDE_BYTES {
            return Err(bad("containers"));
        }
        if !is_lower_hex(&c.text_digest, 64) {
            return Err(bad("text_digest"));
        }
        let s = c.span;
        let Some(file) = model.files.get(s.file) else {
            return Err(bad("span file"));
        };
        let on_side = match s.side {
            SpanSide::Old => &file.old_path_bytes_hex,
            SpanSide::New => &file.new_path_bytes_hex,
        };
        if on_side.as_deref() != Some(n.path_bytes_hex.as_str()) {
            return Err(bad("span path"));
        }
        // The gate is the display path of the file, for both sides: the new
        // path, or the old one for a deleted file (as the builder reads it).
        // A file renamed from `.txt` to `.md` has clause nodes on its old side
        // at the old path, and a file renamed to `.txt` has none.
        let display = file
            .new_path_bytes_hex
            .as_deref()
            .or(file.old_path_bytes_hex.as_deref());
        let markdown = if display == Some(n.path_bytes_hex.as_str()) {
            is_markdown_path(&path)
        } else {
            display
                .filter(|h| h.len() <= 2 * MAX_PATH_BYTES)
                .and_then(unhex)
                .is_some_and(|b| is_markdown_path(&b))
        };
        if !markdown {
            return Err(bad("span not Markdown"));
        }
        if s.len == 0 {
            return Err(bad("span len"));
        }
        if s.start.checked_add(s.len).is_none() {
            return Err(bad("span range"));
        }
    }

    let hunks: HashMap<&str, &ModelHunk> = model.hunks.iter().map(|h| (h.id.as_str(), h)).collect();
    let node_at: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    for (i, e) in model
        .edges
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind == EdgeKind::InClause)
    {
        let bad = |what: &str| fail("graph_clause", format!("edge {i}: {what}"));
        // The loop over the edges in `check_graph` has put each end where it
        // belongs, and the loop above has vouched for the fields of the node.
        let (Some(h), Some(c)) = (
            hunks.get(e.from.as_str()),
            node_at
                .get(e.to.as_str())
                .and_then(|&k| nodes.get(k))
                .and_then(|n| n.clause.as_ref()),
        ) else {
            continue;
        };
        if h.file != c.span.file {
            return Err(bad("hunk is in another file"));
        }
        if e.evidence.as_slice() != [c.span] || e.evidence_total != 1 {
            return Err(bad("evidence"));
        }
        let meets = side_range(h, c.span.side).is_some_and(|(start, len)| {
            !meeting(&[(0, start, len)], c.span.start, c.span.len).is_empty()
        });
        if !meets {
            return Err(bad("hunk does not meet the clause"));
        }
    }
    Ok(())
}

// The steps of `check_matches`, for the tests that count them.
#[cfg(test)]
thread_local! {
    static MATCH_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The steps `check_matches` has taken on this thread since the last reset.
#[cfg(test)]
pub(super) fn match_steps() -> usize {
    MATCH_STEPS.with(|c| c.get())
}

#[cfg(test)]
pub(super) fn reset_match_steps() {
    MATCH_STEPS.with(|c| c.set(0));
}

/// One step of `check_matches`, counted for the tests.
fn tick() {
    #[cfg(test)]
    MATCH_STEPS.with(|c| c.set(c.get().saturating_add(1)));
}

/// `graph_match` (M3.2), from the model alone. `check_graph` has counted the
/// `clause_matches` edges (at most the shared cap of 50,000 with `in_clause`, and
/// at most half the clause nodes), put each between two clause nodes, checked
/// that `matched` is on this kind alone, and `check_clauses` has vouched for the
/// fields of the nodes (the side, the span, the digest). Per edge, in this order:
///
/// - the `from` end is a head clause (side `new`) and the `to` end a base clause
///   (side `old`);
/// - the two ends are in one file, or, in two, the edge is the exact pass across
///   files: `block_exact`, `moved`, equal text, not `ambiguous`, one kind;
/// - `similarity_milli` is at most 1000 and is 1000 exactly when `text_equal`;
///   the provenance is `deterministic` exactly when `text_equal`; and
///   `text_equal` is whether the two text digests are equal;
/// - the two kinds pair by the matcher's own gate (`kinds_pair`);
/// - `block_exact` needs equal text, and `section_exact` too unless the two ends
///   are headings (a heading's text has its `#` marks, which the key of a section
///   leaves out, so a heading that changed its level is a `section_exact` pair of
///   unequal text); `ambiguous` is the flag of the passes that pair equal
///   clauses or equal sections by order, so it needs `block_exact` or
///   `section_exact`;
/// - the evidence is the span of the base clause, then the span of the head
///   clause, two in all;
/// - a clause is an end of one match edge at most;
/// - a hunk meets one end at least: a pair that no hunk meets is never made.
///
/// What it does not say is the recompute's: which clauses the matcher pairs, the
/// score of two clauses that differ, `via` of a pair of unequal text and `relation`
/// (`in_place`, `moved` or `reordered` needs the sections of both sides).
///
/// Linear: a flag for each node (nodes are bounded already), two passes over the
/// edges, and a lookup for each end. Each step is counted for the tests.
pub(super) fn check_matches(model: &Model, node_at: &HashMap<&str, usize>) -> Result<(), Error> {
    let (nodes, edges) = (&model.nodes, &model.edges);
    if !edges.iter().any(|e| e.kind == EdgeKind::ClauseMatches) {
        return Ok(());
    }
    // The nodes that a hunk meets: the end of an `in_clause` edge.
    let mut has_hunk = vec![false; nodes.len()];
    for e in edges {
        tick();
        if e.kind == EdgeKind::InClause
            && let Some(flag) = node_at
                .get(e.to.as_str())
                .and_then(|&k| has_hunk.get_mut(k))
        {
            *flag = true;
        }
    }
    // The ends of the match edges seen so far: a head clause and a base clause
    // are different nodes (their sides differ), so one flag for each node does.
    let mut taken = vec![false; nodes.len()];
    for (i, e) in edges
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind == EdgeKind::ClauseMatches)
    {
        tick();
        let bad = |what: &str| fail("graph_match", format!("edge {i}: {what}"));
        let (Some(m), Some(&h), Some(&b)) = (
            e.matched.as_ref(),
            node_at.get(e.from.as_str()),
            node_at.get(e.to.as_str()),
        ) else {
            return Err(bad("ends"));
        };
        let (Some(head), Some(base)) = (
            nodes.get(h).and_then(|n| n.clause.as_ref()),
            nodes.get(b).and_then(|n| n.clause.as_ref()),
        ) else {
            return Err(bad("ends"));
        };
        if head.side != SpanSide::New {
            return Err(bad("from is not a head clause"));
        }
        if base.side != SpanSide::Old {
            return Err(bad("to is not a base clause"));
        }
        if head.span.file != base.span.file
            && !(m.via == ClauseVia::BlockExact
                && m.relation == ClauseRelation::Moved
                && m.text_equal
                && !m.ambiguous
                && head.block_kind == base.block_kind)
        {
            return Err(bad("two files, and not an exact move"));
        }
        if m.similarity_milli > 1000 {
            return Err(bad("similarity_milli above 1000"));
        }
        if (m.similarity_milli == 1000) != m.text_equal {
            return Err(bad("similarity_milli is 1000 exactly when text_equal"));
        }
        if (e.provenance == Provenance::Deterministic) != m.text_equal {
            return Err(bad("provenance is deterministic exactly when text_equal"));
        }
        if m.text_equal != (head.text_digest == base.text_digest) {
            return Err(bad("text_equal is not whether the text digests are equal"));
        }
        if !kinds_pair(base.block_kind, head.block_kind) {
            return Err(bad("kinds do not pair"));
        }
        match m.via {
            ClauseVia::SectionExact
                if !m.text_equal
                    && !(head.block_kind == BlockKind::Heading
                        && base.block_kind == BlockKind::Heading) =>
            {
                return Err(bad(
                    "section_exact with unequal text, and not a heading pair",
                ));
            }
            ClauseVia::BlockExact if !m.text_equal => {
                return Err(bad("block_exact with unequal text"));
            }
            _ => {}
        }
        if m.ambiguous && !matches!(m.via, ClauseVia::BlockExact | ClauseVia::SectionExact) {
            return Err(bad("ambiguous, and not block_exact or section_exact"));
        }
        if e.evidence_total != 2 {
            return Err(bad("evidence_total is not 2"));
        }
        if e.evidence.as_slice() != [base.span, head.span] {
            return Err(bad("evidence is not the base span and the head span"));
        }
        for (k, what) in [
            (h, "head clause in two matches"),
            (b, "base clause in two matches"),
        ] {
            match taken.get_mut(k) {
                Some(flag) if !*flag => *flag = true,
                _ => return Err(bad(what)),
            }
        }
        if !(has_hunk.get(h).copied().unwrap_or(false) || has_hunk.get(b).copied().unwrap_or(false))
        {
            return Err(bad("no hunk at either end"));
        }
    }
    Ok(())
}

// The steps of `check_wording`, for the tests that count them.
#[cfg(test)]
thread_local! {
    static WORDING_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The steps `check_wording` has taken on this thread since the last reset.
#[cfg(test)]
pub(super) fn wording_steps() -> usize {
    WORDING_STEPS.with(|c| c.get())
}

#[cfg(test)]
pub(super) fn reset_wording_steps() {
    WORDING_STEPS.with(|c| c.set(0));
}

// The work `check_wording_text` has charged to the scan budget, for the tests.
#[cfg(test)]
thread_local! {
    static WORDING_TEXT_COST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The work charged to the scan budget by `check_wording_text` on this thread
/// since the last reset.
#[cfg(test)]
pub(super) fn wording_text_cost() -> usize {
    WORDING_TEXT_COST.with(|c| c.get())
}

#[cfg(test)]
pub(super) fn reset_wording_text_cost() {
    WORDING_TEXT_COST.with(|c| c.set(0));
}

/// One step of `check_wording`, counted for the tests.
fn wtick() {
    #[cfg(test)]
    WORDING_STEPS.with(|c| c.set(c.get().saturating_add(1)));
}

/// Most classes and rules a wording lists: one of each kind of the engine (M3.3).
const MAX_CLASSES: usize = 6;
const MAX_RULES: usize = 12;

/// The class a rule gives, as `wording::Rule::class` of the engine (a test says
/// so for every rule).
pub(super) fn class_of(rule: WordingRule) -> WordingClass {
    match rule {
        WordingRule::Add | WordingRule::AddModal => WordingClass::Added,
        WordingRule::Remove | WordingRule::RemoveModal => WordingClass::Removed,
        WordingRule::Up | WordingRule::UpMax => WordingClass::Strengthened,
        WordingRule::Down | WordingRule::DownMax => WordingClass::Weakened,
        WordingRule::Flip => WordingClass::Reversed,
        WordingRule::ScopeCondition
        | WordingRule::ScopeQuantifier
        | WordingRule::ScopeReference => WordingClass::Rescoped,
    }
}

/// `graph_wording`, the counts (M3.3), read for each clause node by `check_graph`
/// before the byte budget is summed and before any modal, signal, class or rule is
/// read: at most 16 modals, 16 signals, 6 classes and 12 rules. No count
/// allocates or loops.
fn check_wording_counts(i: usize, w: &Wording) -> Result<(), Error> {
    for (n, most, what) in [
        (w.modals.len(), MAX_MODALS, "modals"),
        (w.signals.len(), MAX_SIGNALS, "signals"),
        (w.classes.len(), MAX_CLASSES, "classes"),
        (w.rules.len(), MAX_RULES, "rules"),
    ] {
        if n > most {
            return Err(fail(
                "graph_wording",
                format!("node {i}: {n} {what}, at most {most}"),
            ));
        }
    }
    Ok(())
}

/// What a clause node is in the match edges of the model.
#[derive(Clone, Copy)]
enum Role {
    /// An end of no match edge.
    Alone,
    /// The head end of a match edge, with the index of the base end.
    Head(usize),
    /// The base end of a match edge.
    Base,
}

/// `graph_wording` (M3.3), from the model alone. `check_graph` has counted the
/// modals, signals, classes and rules of each node (`check_wording_counts`), put
/// the match edges between clause nodes of side `new` (from) and `old` (to)
/// (`graph_match`) and vouched for the byte range of each clause node. Per clause
/// node that has `wording`, in this order:
///
/// - the block kind is a heading, a paragraph or a table row;
/// - there is a modal or a class;
/// - each modal: a range of at least one byte inside the clause, after the end of
///   the one before, an entry that is in the table, and a confidence that the
///   entry allows (its own value, or the one for capitals);
/// - `modals_cut` is `true` only with exactly 16 modals;
/// - the classes are sorted by rank without repeats, so are the rules, and the
///   classes are the classes of the rules;
/// - `confidence_milli` is there exactly when a class is, and is at most 1000;
/// - what the role of the node in the match edges allows: no class on the base end
///   of a match edge; for a clause with no partner no class, or the class its
///   state names by the rule `add` or `remove`; the head end of a match edge may
///   have any class;
/// - `signals` are there only when the classes are exactly `rescoped`, each of a
///   scope rule, inside the head clause (side `new`) or the base clause (side
///   `old`), whose byte range the partner node has.
///
/// The bytes of the file are `check_wording_text`'s. What is left is the
/// recompute's: which words are modal words, which class the rules give, the
/// confidence of the node and the scope signals.
///
/// Linear: a role for each node, one pass over the edges and one over the nodes,
/// and for each node at most 16 + 16 + 6 + 12 elements. Each step is counted for
/// the tests.
pub(super) fn check_wording(model: &Model, node_at: &HashMap<&str, usize>) -> Result<(), Error> {
    let nodes = &model.nodes;
    let has = |n: &Node| n.clause.as_ref().is_some_and(|c| c.wording.is_some());
    if !nodes.iter().any(has) {
        return Ok(());
    }
    let mut role = vec![Role::Alone; nodes.len()];
    for e in model
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::ClauseMatches)
    {
        wtick();
        if let (Some(&h), Some(&b)) = (node_at.get(e.from.as_str()), node_at.get(e.to.as_str())) {
            if let Some(r) = role.get_mut(h) {
                *r = Role::Head(b);
            }
            if let Some(r) = role.get_mut(b) {
                *r = Role::Base;
            }
        }
    }
    for (i, n) in nodes.iter().enumerate() {
        let Some((c, w)) = n
            .clause
            .as_ref()
            .filter(|_| n.kind == NodeKind::Clause)
            .and_then(|c| Some((c, c.wording.as_ref()?)))
        else {
            continue;
        };
        wtick();
        let bad = |what: &str| fail("graph_wording", format!("node {i}: {what}"));
        let here = role.get(i).copied().unwrap_or(Role::Alone);
        if !matches!(
            c.block_kind,
            BlockKind::Heading | BlockKind::Paragraph | BlockKind::TableRow
        ) {
            return Err(bad("block kind"));
        }
        if w.modals.is_empty() && w.classes.is_empty() {
            return Err(bad("no modals and no classes"));
        }
        let (lo, hi) = (c.byte_start, c.byte_start.saturating_add(c.byte_len));
        let mut after = lo;
        for (j, m) in w.modals.iter().enumerate() {
            wtick();
            let Some(end) = m.start.checked_add(m.len) else {
                return Err(bad(&format!("modal {j}: range")));
            };
            if m.len == 0 || m.start < lo || end > hi {
                return Err(bad(&format!("modal {j}: range")));
            }
            if m.start < after {
                return Err(bad(&format!("modal {j}: not after the one before")));
            }
            after = end;
            let Some(e) = ENTRIES.iter().find(|e| e.id == m.entry) else {
                return Err(bad(&format!("modal {j}: entry")));
            };
            if m.confidence_milli != e.confidence_milli
                && m.confidence_milli != e.caps_confidence_milli
            {
                return Err(bad(&format!("modal {j}: confidence")));
            }
        }
        let cut_fits = match w.modals_cut {
            None => true,
            Some(cut) => cut && w.modals.len() == MAX_MODALS,
        };
        if !cut_fits {
            return Err(bad("modals_cut"));
        }
        let (mut by_class, mut last) = (0u8, None::<u8>);
        for class in &w.classes {
            wtick();
            if last.is_some_and(|p| p >= class.rank()) {
                return Err(bad("classes not sorted"));
            }
            last = Some(class.rank());
            by_class |= 1 << class.rank();
        }
        let (mut by_rule, mut last) = (0u8, None::<u8>);
        for rule in &w.rules {
            wtick();
            if last.is_some_and(|p| p >= rule.rank()) {
                return Err(bad("rules not sorted"));
            }
            last = Some(rule.rank());
            by_rule |= 1 << class_of(*rule).rank();
        }
        if by_class != by_rule {
            return Err(bad("classes are not the classes of the rules"));
        }
        if w.confidence_milli.is_some() != !w.classes.is_empty()
            || w.confidence_milli.is_some_and(|v| v > 1000)
        {
            return Err(bad("confidence_milli"));
        }
        match here {
            Role::Base if !w.classes.is_empty() => return Err(bad("class on a base clause")),
            Role::Alone => {
                let of_state = match n.state {
                    DocState::Added => Some((WordingClass::Added, WordingRule::Add)),
                    DocState::Removed => Some((WordingClass::Removed, WordingRule::Remove)),
                    _ => None,
                };
                let fits = w.classes.is_empty()
                    || of_state
                        .is_some_and(|(class, rule)| w.classes == [class] && w.rules == [rule]);
                if !fits {
                    return Err(bad(
                        "a class of a clause with no partner is not the one of its state",
                    ));
                }
            }
            _ => {}
        }
        if !w.signals.is_empty() && w.classes != [WordingClass::Rescoped] {
            return Err(bad("signals, and the classes are not exactly rescoped"));
        }
        let partner = match here {
            Role::Head(b) => nodes
                .get(b)
                .and_then(|p| p.clause.as_ref())
                .map(|p| (p.byte_start, p.byte_start.saturating_add(p.byte_len))),
            _ => None,
        };
        for (j, s) in w.signals.iter().enumerate() {
            wtick();
            if !matches!(
                s.rule,
                WordingRule::ScopeCondition
                    | WordingRule::ScopeQuantifier
                    | WordingRule::ScopeReference
            ) {
                return Err(bad(&format!("signal {j}: rule")));
            }
            let own = if s.side == c.side {
                Some((lo, hi))
            } else {
                partner
            };
            let inside = s.len > 0
                && own.is_some_and(|(from, to)| {
                    s.start >= from && s.start.checked_add(s.len).is_some_and(|end| end <= to)
                });
            if !inside {
                return Err(bad(&format!("signal {j}: range")));
            }
        }
    }
    Ok(())
}

/// `graph_wording`, from the text (M3.3): each modal word of a clause node is
/// what its entry says. Its range in the file is the clause range, which
/// `check_clause_text` has put inside the blob, so the text of the clause is read
/// from the blob and each modal is matched there by the matcher of the lexicon
/// (`match_entry`): the entry's words in ASCII case (capitals only for an entry of
/// the upper-case tier), a gap of one to three units between the two words of a
/// form (a line break and the prefix of its container are one unit), an
/// apostrophe of one byte or of three, and no word byte after it. The bytes read
/// for each modal are charged to `scan_left`. A range that starts inside a multi-byte character, or that ends
/// inside one, is not that text, so the range is on character boundaries. The
/// confidence is the one of the case: the entry's value for capitals when the
/// bytes hold no lower-case letter, the other value otherwise. Which words are
/// modal words (not in a code span, a URL or a tag) is the recompute's.
fn check_wording_text(
    i: usize,
    c: &ClauseFields,
    blob: &[u8],
    scan_left: &mut usize,
) -> Result<(), Error> {
    let Some(w) = c.wording.as_ref() else {
        return Ok(());
    };
    let Some(node) = c
        .byte_start
        .checked_add(c.byte_len)
        .and_then(|end| blob.get(c.byte_start..end))
    else {
        return Ok(());
    };
    for (j, m) in w.modals.iter().enumerate() {
        let Some(e) = ENTRIES.iter().find(|e| e.id == m.entry) else {
            continue;
        };
        let at = m.start.checked_sub(c.byte_start);
        let end = at.and_then(|at| at.checked_add(m.len));
        let (Some(at), Some(end)) = (at, end) else {
            return Err(fail("graph_wording", format!("node {i}: modal {j}: text")));
        };
        // The gap between the two words of a form is a run of any length, and a
        // hostile model can name the same bytes from many nodes, so the bytes
        // `match_entry` reads are charged to the scan budget, one more for the word.
        let mut work = 0;
        let found = match_entry(node, at, e, &mut work);
        let cost = usize::try_from(work).map_or(usize::MAX, |w| w.saturating_add(1));
        if cost > *scan_left {
            return Err(fail(
                "graph_wording",
                format!("node {i}: modal {j}: scan budget"),
            ));
        }
        *scan_left -= cost;
        #[cfg(test)]
        WORDING_TEXT_COST.with(|c| c.set(c.get() + cost));
        if found != Some(end) {
            return Err(fail("graph_wording", format!("node {i}: modal {j}: text")));
        }
        let capitals = node
            .get(at..end)
            .is_some_and(|t| !t.iter().any(u8::is_ascii_lowercase));
        let want = if capitals {
            e.caps_confidence_milli
        } else {
            e.confidence_milli
        };
        if m.confidence_milli != want {
            return Err(fail(
                "graph_wording",
                format!("node {i}: modal {j}: confidence for the case of its text"),
            ));
        }
    }
    Ok(())
}

/// `graph_clause`, the content kind: each clause node lies in a file of content
/// kind `governance`, the kind of its first hunk (the engine's own rule, as in
/// `check_test_links`). It runs after `check_classification`, which has put the
/// kind of each hunk equal to the one the rules give its path, so a model that
/// lies about a kind says `content_kind_mismatch` first, and the kind read here
/// is the true one.
pub(super) fn check_clause_kinds(model: &Model) -> Result<(), Error> {
    let mut kind_of: Vec<Option<ContentKind>> = vec![None; model.files.len()];
    for h in &model.hunks {
        if let Some(slot) = kind_of.get_mut(h.file) {
            slot.get_or_insert(h.content_kind);
        }
    }
    for (i, n) in model.nodes.iter().enumerate() {
        let Some(c) = n.clause.as_ref().filter(|_| n.kind == NodeKind::Clause) else {
            continue;
        };
        let kind = kind_of.get(c.span.file).copied().flatten();
        if kind != Some(ContentKind::Governance) {
            return Err(fail("graph_clause", format!("node {i}: span content kind")));
        }
    }
    Ok(())
}

/// The headings of a clause node: as many texts as sources, at most
/// `MAX_HEADING_DEPTH`, each source lowercase hex of at most
/// `MAX_HEADING_BYTES` bytes (bounded before it is decoded) and valid UTF-8,
/// and each text the one `shown_heading` makes of the source, which is the text
/// the stage made it from. `heading_cut` is `true`
/// or absent. The full heading is not in the model, so the check cannot tell a
/// cut that happened from one that did not: a cut keeps at least
/// `MAX_HEADING_BYTES - 3` bytes (it steps back over at most three bytes of a
/// character), so `true` needs an entry that long. Whether it was cut is the
/// recompute's. The error is the text after `node {i}: `.
fn check_headings(c: &ClauseFields) -> Result<(), String> {
    let (texts, sources) = (&c.heading_path, &c.heading_path_hex);
    if texts.len() != sources.len() {
        return Err("heading_path and heading_path_hex differ in length".to_owned());
    }
    if texts.len() > MAX_HEADING_DEPTH {
        return Err(format!(
            "{} headings, at most {MAX_HEADING_DEPTH}",
            texts.len()
        ));
    }
    let mut longest = 0usize;
    for (j, (text, source)) in texts.iter().zip(sources).enumerate() {
        let hex_bad = || format!("heading_path_hex {j}");
        if source.len() > 2 * MAX_HEADING_BYTES {
            return Err(format!("{}: over {MAX_HEADING_BYTES} bytes", hex_bad()));
        }
        let bytes = unhex(source).ok_or_else(hex_bad)?;
        let shown = std::str::from_utf8(&bytes).map_err(|_| hex_bad())?;
        // At most 256 bytes escape to at most 1,024 (no character escapes to more
        // than four bytes for each byte it has), so the second cut of
        // `shown_heading` never takes anything here: the text is the one the stage
        // made, and the source is the one it kept.
        let made = shown_heading(shown, MAX_HEADING_BYTES, MAX_HEADING_ESCAPED_BYTES);
        if *made.text != **text {
            return Err(format!("heading_path {j}"));
        }
        longest = longest.max(bytes.len());
    }
    match c.heading_cut {
        None => Ok(()),
        Some(true) if longest.saturating_add(3) >= MAX_HEADING_BYTES => Ok(()),
        Some(_) => Err("heading_cut".to_owned()),
    }
}

/// The number of `\n` before byte `at` of a blob, from its line starts: the
/// first line of a byte, and the same count the stage uses to place a clause.
fn newlines_before(blob: &[u8], starts: &[u32], at: usize) -> usize {
    if at < blob.len() {
        starts
            .partition_point(|&s| usize::try_from(s).is_ok_and(|s| s <= at))
            .saturating_sub(1)
    } else {
        // At or past the end: every newline, the last of which starts no line.
        starts
            .len()
            .saturating_sub(1)
            .saturating_add(usize::from(blob.last() == Some(&b'\n')))
    }
}

/// `graph_clause`, from the text: the bytes of a clause node lie inside its side
/// of its file, and its span is the lines they are on, counted as the stage
/// counts them (the number of `\n` before the first byte, and before the last),
/// so a span cannot reach past the file, nor name lines that its bytes are not
/// on. Which bytes are the clause is the recompute's.
fn check_clause_text(i: usize, c: &ClauseFields, blob: &[u8], starts: &[u32]) -> Result<(), Error> {
    let bad = |what: &str| fail("graph_clause", format!("node {i}: {what}"));
    let end = c
        .byte_start
        .checked_add(c.byte_len)
        .filter(|&end| end <= blob.len())
        .ok_or_else(|| bad("bytes past the file"))?;
    let first = newlines_before(blob, starts, c.byte_start);
    let last = newlines_before(blob, starts, end.saturating_sub(1).max(c.byte_start));
    if (c.span.start, c.span.len) != (first, last.saturating_sub(first).saturating_add(1)) {
        return Err(bad("span is not the lines of its bytes"));
    }
    Ok(())
}

/// The files by the exact bytes of their paths, the old and the new. A path
/// belongs to one file (step 2), and both spellings are lowercase hex, so equal
/// text is equal bytes.
struct Homes<'a> {
    old: HashMap<&'a str, usize>,
    new: HashMap<&'a str, usize>,
}

impl<'a> Homes<'a> {
    fn new(model: &'a Model) -> Homes<'a> {
        let by = |hex: fn(&ModelFile) -> &Option<String>| -> HashMap<&'a str, usize> {
            model
                .files
                .iter()
                .enumerate()
                .filter_map(|(i, f)| Some((hex(f).as_deref()?, i)))
                .collect()
        };
        Homes {
            old: by(|f| &f.old_path_bytes_hex),
            new: by(|f| &f.new_path_bytes_hex),
        }
    }

    /// The file that has this path on this side.
    fn of(&self, path_hex: &str, side: SpanSide) -> Option<usize> {
        match side {
            SpanSide::Old => &self.old,
            SpanSide::New => &self.new,
        }
        .get(path_hex)
        .copied()
    }
}

/// `graph_doc`: each node is used by an edge, its path text is the escape of its
/// path bytes, and the fields that fit its kind are present. The hex of the path
/// is bounded before it is decoded, at `MAX_NODE_PATH_BYTES` of path (twice
/// `MAX_PATH_BYTES`: 16,384 digits). A path is at most `MAX_PATH_BYTES` for a
/// changed file and for the unchanged files the engine scans (R38, R79), but not
/// for a doc: it is named for its directory, which is a parent of a changed path,
/// so it is at most 8 bytes longer (`/AGENTS.md`). A bound of `MAX_PATH_BYTES`
/// would refuse an honest model (#123), and the longer one costs no allocation
/// that matters. A `doc`
/// node's id is the hash of its path bytes, and its state follows the files
/// (R72). A symbol node has its R77 fields, and its state is one of the symbol
/// ones; `check_symbol` takes it from there. A test node has its own code and its
/// own checks, `check_test_node`.
fn check_docs(model: &Model, used: &[bool]) -> Result<(), Error> {
    if model.nodes.is_empty() {
        return Ok(());
    }
    let homes = Homes::new(model);
    for (i, n) in model.nodes.iter().enumerate() {
        if n.kind == NodeKind::Test {
            // R82, R86: the fields, the id, the state and the path of a test node.
            // They have a code of their own, so none of the checks below runs.
            check_test_node(model, &homes, i, n, used.get(i).copied().unwrap_or(false))?;
            continue;
        }
        // A clause node has its own code and its own checks, `check_clauses`.
        if n.kind == NodeKind::Clause {
            continue;
        }
        let bad = |what: &str| fail("graph_doc", format!("node {i}: {what}"));
        if !used.get(i).copied().unwrap_or(false) {
            return Err(bad("no edge"));
        }
        if n.path_bytes_hex.len() > 2 * MAX_NODE_PATH_BYTES {
            return Err(bad("path_bytes_hex"));
        }
        let Some(bytes) = unhex(&n.path_bytes_hex).filter(|b| !b.is_empty()) else {
            return Err(bad("path_bytes_hex"));
        };
        if n.path != escape_text(&bytes) {
            return Err(bad("path"));
        }
        if n.kind != NodeKind::Doc {
            // A changed symbol is `added`, `modified` or `removed`, an affected
            // one `unchanged`.
            let fits = match n.kind {
                NodeKind::ChangedSymbol => matches!(
                    n.state,
                    DocState::Added | DocState::Modified | DocState::Removed
                ),
                _ => n.state == DocState::Unchanged,
            };
            let Some(s) = n.symbol.as_ref().filter(|_| fits) else {
                return Err(bad("symbol fields"));
            };
            check_symbol(model, &homes, i, n, s, &bytes)?;
            continue;
        }
        if n.symbol.is_some() {
            return Err(bad("symbol fields on a doc"));
        }
        if n.id != doc_id(&bytes) {
            return Err(bad("id"));
        }
        let state = match homes
            .old
            .get(n.path_bytes_hex.as_str())
            .and_then(|&k| model.files.get(k))
        {
            None => DocState::Unchanged,
            Some(f) if matches!(f.status.as_str(), "deleted" | "renamed") => DocState::Deleted,
            Some(_) => DocState::Modified,
        };
        if n.state != state {
            return Err(bad("state"));
        }
    }
    Ok(())
}

/// `graph_test_node`, from the model alone (R82, R86). A test node is used by an
/// edge, has no symbol fields, and its state is `unchanged`, `modified` or
/// `added`: a deleted test file is no test at the head. The hex of its path is
/// bounded before it is decoded, to `MAX_PATH_BYTES` of path, the same bound that
/// the stage keeps for a test path in both tiers (a doc may be 8 bytes longer, it
/// is named for its directory: see `check_docs`), and its text is the escape of the bytes (I3). Its id is the hash of its own fields for one of the two kinds: the
/// kind is not in the node, so the check hashes the path under each and takes the
/// one that matches. Then the kind says where the path may be: the in-file tests
/// of a source file are at the path of a changed file, and a test file is at no
/// path that the model lists as deleted. Whether the test node should exist at
/// all is the recompute's to say.
fn check_test_node(
    model: &Model,
    homes: &Homes,
    i: usize,
    n: &Node,
    used: bool,
) -> Result<(), Error> {
    let bad = |what: &str| fail("graph_test_node", format!("node {i}: {what}"));
    if !used {
        return Err(bad("no edge"));
    }
    if n.symbol.is_some() {
        return Err(bad("symbol fields"));
    }
    if !matches!(
        n.state,
        DocState::Unchanged | DocState::Modified | DocState::Added
    ) {
        return Err(bad("state"));
    }
    if n.path_bytes_hex.len() > 2 * MAX_PATH_BYTES {
        return Err(bad("path_bytes_hex"));
    }
    let Some(bytes) = unhex(&n.path_bytes_hex).filter(|b| !b.is_empty()) else {
        return Err(bad("path_bytes_hex"));
    };
    if n.path != escape_text(&bytes) {
        return Err(bad("path"));
    }
    let kind = if n.id == test_id(TestKind::File, &bytes) {
        TestKind::File
    } else if n.id == test_id(TestKind::InFile, &bytes) {
        TestKind::InFile
    } else {
        return Err(bad("id"));
    };
    match kind {
        TestKind::InFile => {
            // The head side of a source file that changed: its new path.
            if !homes.new.contains_key(n.path_bytes_hex.as_str()) {
                return Err(bad("in-file path is not a changed file"));
            }
        }
        TestKind::File => {
            let deleted = homes
                .old
                .get(n.path_bytes_hex.as_str())
                .and_then(|&k| model.files.get(k))
                .is_some_and(|f| f.status == "deleted");
            if deleted {
                return Err(bad("path is a deleted file"));
            }
        }
    }
    Ok(())
}

/// `graph_test_links`, from the model alone (R83, R86). For each file:
///
/// - It has `test_links` only if it could have had it: it has a new path, the path
///   is Rust or Python, the content kind of its hunks is `code`, and
///   `not_analyzed` gives it no reason. A file without `test_links` has no
///   `likely_covers` edge into its hunks.
/// - `checked` and `incomplete` are at most as long as their closed sets (read
///   before either is walked), in the set, sorted and without repeats. `checked`
///   is the two tiers of the language: `["in_file", "name"]` for Rust and
///   `["import", "name"]` for Python. `incomplete` has `import_unsupported` for a
///   Rust file (its imports are never read) and not for a Python file.
/// - `links` is at most 16 (the cap of a source file) and equals the number of
///   distinct test nodes that have a `likely_covers` edge into a hunk of the
///   file.
///
/// It runs after `check_graph` (the edges and the nodes are well formed: each
/// edge ends at a hunk) and after the checks of the files and of their
/// classification, so a model that lost its hunks to a claim is refused there
/// first, with the code it always had. What a file's `incomplete` should hold
/// beyond that, and whether a link should exist, is the recompute's. The loops
/// are over the files, the hunks and the edges of the model, which steps 1 and
/// `check_graph` have bounded, and over lists whose length is read first.
pub(super) fn check_test_links(model: &Model) -> Result<(), Error> {
    // The test nodes that link each file: one pair for each (file, test node), at
    // most one for each edge.
    let by_id: HashMap<&str, usize> = model
        .hunks
        .iter()
        .map(|h| (h.id.as_str(), h.file))
        .collect();
    let mut linked: HashSet<(usize, &str)> = HashSet::new();
    for e in model
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::LikelyCovers)
    {
        if let Some(&file) = by_id.get(e.to.as_str()) {
            linked.insert((file, e.from.as_str()));
        }
    }
    let mut links = vec![0usize; model.files.len()];
    for &(file, _) in &linked {
        if let Some(n) = links.get_mut(file) {
            *n += 1;
        }
    }
    // The content kind of each file, from its first hunk (the engine's own
    // rule), and whether `not_analyzed` gives it a reason.
    let mut code = vec![false; model.files.len()];
    let mut seen = vec![false; model.files.len()];
    for h in &model.hunks {
        if let (Some(c), Some(done)) = (code.get_mut(h.file), seen.get_mut(h.file))
            && !std::mem::replace(done, true)
        {
            *c = h.content_kind == ContentKind::Code;
        }
    }
    let mut reason = vec![false; model.files.len()];
    for n in &model.not_analyzed {
        if let Some(r) = reason.get_mut(n.file) {
            *r = true;
        }
    }
    for (i, f) in model.files.iter().enumerate() {
        let bad = |what: &str| fail("graph_test_links", format!("file {i}: {what}"));
        let linking = links.get(i).copied().unwrap_or(0);
        let Some(c) = &f.test_links else {
            if linking > 0 {
                return Err(bad("no test_links, and a test node links it"));
            }
            continue;
        };
        // The language of the new path (R57), which a file that is deleted lacks.
        let Some(hex) = f.new_path_bytes_hex.as_deref() else {
            return Err(bad("no new path"));
        };
        if hex.len() > 2 * MAX_PATH_BYTES {
            return Err(bad("path_bytes_hex"));
        }
        let lang = unhex(hex).and_then(|p| language_for_path(&p));
        let Some(lang) = lang else {
            return Err(bad("not a Rust or Python path"));
        };
        if !code.get(i).copied().unwrap_or(false) {
            return Err(bad("content kind is not code"));
        }
        if reason.get(i).copied().unwrap_or(false) {
            return Err(bad("not analyzed, and it has test_links"));
        }
        for (list, set, what) in [
            (&c.checked, &TEST_LINKS_CHECKED[..], "checked"),
            (&c.incomplete, &TEST_LINKS_INCOMPLETE[..], "incomplete"),
        ] {
            if list.len() > set.len() {
                return Err(bad(&format!(
                    "{what}, {} entries, at most {}",
                    list.len(),
                    set.len()
                )));
            }
            if !list.windows(2).all(|w| w[0] < w[1])
                || !list.iter().all(|c| set.contains(&c.as_str()))
            {
                return Err(bad(&format!("{what} is not sorted, known and unique")));
            }
        }
        let tiers: &[&str] = match lang {
            Language::Rust => &["in_file", "name"],
            Language::Python => &["import", "name"],
        };
        if !c
            .checked
            .iter()
            .map(String::as_str)
            .eq(tiers.iter().copied())
        {
            return Err(bad("checked is not the tiers of its language"));
        }
        let unsupported = c.incomplete.iter().any(|r| r == "import_unsupported");
        match lang {
            Language::Rust if !unsupported => {
                return Err(bad("a Rust file says import_unsupported"));
            }
            Language::Python if unsupported => {
                return Err(bad("a Python file does not say import_unsupported"));
            }
            _ => {}
        }
        if c.links > MAX_COVERS_PER_HUNK {
            return Err(bad(&format!(
                "links {}, at most {MAX_COVERS_PER_HUNK}",
                c.links
            )));
        }
        if c.links != linking {
            return Err(bad(&format!(
                "links {}, test nodes that link it {linking}",
                c.links
            )));
        }
    }
    Ok(())
}

/// `graph_cohort` (R92), from the model alone. It runs last, after
/// `check_graph` (each edge ends at what its kind allows, and the edges are
/// counted against a cap) and after the checks of the hunks, so `model.hunks` and
/// `model.edges` are bounded and well formed here.
///
/// Two counts come first, before any list is walked or any id is read: the
/// number of cohorts is at most the number of hunks, and the lists hold as many
/// entries as there are hunks. Then each cohort in turn: it holds a hunk, its id
/// is 64 lowercase hex digits, its list is strictly ascending as bytes, each entry
/// is a hunk of the model and is in no earlier cohort, and the id is the hash of
/// the list. With the sum right, no repeat and every entry a hunk, each hunk is in
/// exactly one cohort. Last, the edges: the two ends of a `moved_from`,
/// `same_edit_as` or `deviates_from` edge are in one cohort, and so are the hunks
/// that define one changed symbol.
///
/// The order of the cohorts, and whether a cohort should be one at all (a cycle
/// of `uses` makes one that no edge joins), are the recompute's: it rebuilds the
/// cohorts from the nodes and the edges and compares them whole.
pub(super) fn check_cohort(model: &Model) -> Result<(), Error> {
    let hunks = model.hunks.len();
    let bad = |what: String| fail("graph_cohort", what);
    if model.cohorts.len() > hunks {
        return Err(bad(format!(
            "{} cohorts, at most {hunks} hunks",
            model.cohorts.len()
        )));
    }
    // Lengths only: no list is walked. At most `hunks` of them, and each sum is
    // saturating, so a list that no memory could hold cannot wrap it.
    let listed = model
        .cohorts
        .iter()
        .fold(0usize, |sum, c| sum.saturating_add(c.hunks.len()));
    if listed != hunks {
        return Err(bad(format!("{listed} listed hunks, {hunks} hunks")));
    }
    // Each entry is at most `hunks` in all now, so the set and the map are
    // bounded by the hunks the model holds.
    let known: HashSet<&str> = model.hunks.iter().map(|h| h.id.as_str()).collect();
    let mut cohort_of: HashMap<&str, usize> = HashMap::with_capacity(hunks);
    for (i, c) in model.cohorts.iter().enumerate() {
        if c.hunks.is_empty() {
            return Err(bad(format!("cohort {i}: no hunks")));
        }
        if c.id.len() != 64 || !c.id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(bad(format!(
                "cohort {i}: id is not 64 lowercase hex digits"
            )));
        }
        if !c.hunks.windows(2).all(|w| w[0] < w[1]) {
            return Err(bad(format!(
                "cohort {i}: hunks are not ascending without repeats"
            )));
        }
        for (j, h) in c.hunks.iter().enumerate() {
            if !known.contains(h.as_str()) {
                return Err(bad(format!(
                    "cohort {i}: entry {j} is not a hunk of the model"
                )));
            }
            if let Some(first) = cohort_of.insert(h.as_str(), i) {
                return Err(bad(format!(
                    "cohort {i}: entry {j} is also in cohort {first}"
                )));
            }
        }
        let members: Vec<&str> = c.hunks.iter().map(String::as_str).collect();
        if cohort_id(&members) != c.id {
            return Err(bad(format!("cohort {i}: id is not the hash of its hunks")));
        }
    }
    // The cohort of the first hunk seen to define each changed symbol.
    let mut definer: HashMap<&str, usize> = HashMap::new();
    for (at, e) in model.edges.iter().enumerate() {
        let ends = (cohort_of.get(e.from.as_str()), cohort_of.get(e.to.as_str()));
        match (e.kind, ends) {
            (
                EdgeKind::MovedFrom | EdgeKind::SameEditAs | EdgeKind::DeviatesFrom,
                (Some(&a), Some(&b)),
            ) if a != b => {
                let kind = match e.kind {
                    EdgeKind::MovedFrom => "moved_from",
                    EdgeKind::SameEditAs => "same_edit_as",
                    _ => "deviates_from",
                };
                return Err(bad(format!(
                    "edge {at}: {kind} joins hunks of cohorts {a} and {b}"
                )));
            }
            (EdgeKind::Defines, (Some(&a), _)) => {
                let first = *definer.entry(e.to.as_str()).or_insert(a);
                if first != a {
                    return Err(bad(format!(
                        "edge {at}: a changed symbol is defined in cohort {first} and in cohort {a}"
                    )));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `graph_symbol`, from the model alone: the id is a lowercase SHA-256, the name
/// is at most 256 bytes (the hex is bounded before it is decoded), not empty, and
/// its text is the escape of its bytes (I3); the language is the one of the path
/// that names the file, the kind is one of that language's, a removed symbol is on
/// the old side and every other on the new, the range is one line or more and does
/// not wrap, and a changed symbol lies in a changed file, on the side it names.
///
/// The enums close the sets of `symbol_kind`, `side`, `state` and `lang` in a
/// model of Rust types, so a value outside them cannot be built. Whether the id is
/// the hash of the node's own fields (the ordinal is not in the node) and whether
/// the range lies inside the text need the file: `check_graph_bytes` does that.
/// What stays with the recompute is the ordinal, the lines the definition
/// really has, and whether the symbol exists at all.
fn check_symbol(
    model: &Model,
    homes: &Homes,
    i: usize,
    n: &Node,
    s: &SymbolFields,
    path: &[u8],
) -> Result<(), Error> {
    let bad = |what: &str| fail("graph_symbol", format!("node {i}: {what}"));
    if n.id.len() != 64 || !n.id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(bad("id"));
    }
    if s.name_bytes_hex.len() > 2 * MAX_NAME_BYTES {
        return Err(bad("name over 256 bytes"));
    }
    let Some(name) = unhex(&s.name_bytes_hex) else {
        return Err(bad("name_bytes_hex"));
    };
    if name.is_empty() {
        return Err(bad("no name"));
    }
    if s.name != escape_text(&name) {
        return Err(bad("name"));
    }
    // The language of the path that names the file: its new path, else its old
    // one (R57). A node at the old path of a renamed file is named by the new.
    let file = homes
        .new
        .get(n.path_bytes_hex.as_str())
        .or_else(|| homes.old.get(n.path_bytes_hex.as_str()))
        .and_then(|&k| model.files.get(k));
    let other = file
        .and_then(|f| f.new_path_bytes_hex.as_deref())
        .filter(|h| *h != n.path_bytes_hex);
    let naming = match other {
        Some(h) => Cow::Owned(unhex(h).ok_or_else(|| bad("language"))?),
        None => Cow::Borrowed(path),
    };
    if language_for_path(&naming) != Some(s.lang) {
        return Err(bad("language"));
    }
    let fits = match s.lang {
        Language::Rust => s.symbol_kind != SymKind::Class,
        Language::Python => matches!(s.symbol_kind, SymKind::Function | SymKind::Class),
    };
    if !fits {
        return Err(bad("kind"));
    }
    if (n.state == DocState::Removed) != (s.side == SpanSide::Old) {
        return Err(bad("side"));
    }
    if s.len == 0 {
        return Err(bad("len"));
    }
    if s.start.checked_add(s.len).is_none() {
        return Err(bad("range"));
    }
    if n.kind == NodeKind::ChangedSymbol && homes.of(&n.path_bytes_hex, s.side).is_none() {
        return Err(bad("not a changed file"));
    }
    Ok(())
}

// The work the blob stage may spend (R80). Tests lower them.
#[cfg(test)]
thread_local! {
    static CAPS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((MAX_ID_HASHES, MAX_TEXT_SCAN)) };
}

/// The most SHA-256 hashes the search for the ordinal of a symbol id may spend in
/// all. Past it the ids that are left are the recompute's. One hash costs about a
/// microsecond, so this is a fifth of a second.
const MAX_ID_HASHES: usize = 200_000;

/// The most bytes of lines the `graph_uses_text` search may read in all, each
/// span charged the bytes up to the end of the name, or the whole line when it
/// holds none. An honest model, at 100,000 edges of 32 spans on lines of a few
/// dozen bytes, is a half of this.
const MAX_TEXT_SCAN: usize = 256 * 1024 * 1024;

/// The longest path a node may carry, in bytes of path (the hex is twice as many
/// digits): twice the longest path of a changed file (R38), which the unchanged
/// files the engine scans obey too. A doc may be 8 bytes longer than that, so the
/// bound of a doc cannot be `MAX_PATH_BYTES`; it is a round bound, as the cap of
/// a test node is not (`check_test_node`).
const MAX_NODE_PATH_BYTES: usize = 2 * MAX_PATH_BYTES;

/// `(id hashes, scan bytes)`, or what a test set.
fn caps() -> (usize, usize) {
    #[cfg(test)]
    return CAPS.with(|c| c.get());
    #[cfg(not(test))]
    (MAX_ID_HASHES, MAX_TEXT_SCAN)
}

/// Sets the caps for this thread until it is dropped.
#[cfg(test)]
pub(super) struct Caps(());

#[cfg(test)]
impl Caps {
    pub(super) fn set(hashes: usize, scan: usize) -> Caps {
        CAPS.with(|c| c.set((hashes, scan)));
        Caps(())
    }
}

#[cfg(test)]
impl Drop for Caps {
    fn drop(&mut self) {
        CAPS.with(|c| c.set((MAX_ID_HASHES, MAX_TEXT_SCAN)));
    }
}

/// The offset just past the first occurrence of `needle` in `hay`. Knuth, Morris
/// and Pratt: linear in `hay`, whatever the two hold, and no allocation, because
/// a name is at most `MAX_NAME_BYTES` bytes and the longest border of a prefix is
/// shorter than that. A needle that is empty or longer than that finds nothing.
pub(super) fn find_end(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > MAX_NAME_BYTES {
        return None;
    }
    // `border[i]` is the length of the longest proper border of `needle[..=i]`.
    let mut border = [0u8; MAX_NAME_BYTES];
    let mut k = 0usize;
    for i in 1..needle.len() {
        while k > 0 && needle.get(i) != needle.get(k) {
            k = usize::from(border.get(k - 1).copied().unwrap_or(0));
        }
        if needle.get(i) == needle.get(k) {
            k += 1;
        }
        if let Some(slot) = border.get_mut(i) {
            *slot = u8::try_from(k).unwrap_or(u8::MAX);
        }
    }
    let mut k = 0usize;
    for (i, b) in hay.iter().enumerate() {
        while k > 0 && Some(b) != needle.get(k) {
            k = usize::from(border.get(k - 1).copied().unwrap_or(0));
        }
        if Some(b) == needle.get(k) {
            k += 1;
        }
        if k == needle.len() {
            return Some(i + 1);
        }
    }
    None
}

/// The bytes of line `line` (0-based), with its newline, or `None` past the end.
fn line_at<'a>(blob: &'a [u8], starts: &[u32], line: usize) -> Option<&'a [u8]> {
    let from = usize::try_from(*starts.get(line)?).ok()?;
    let to = match line.checked_add(1).and_then(|n| starts.get(n)) {
        Some(&s) => usize::try_from(s).ok()?,
        None => blob.len(),
    };
    blob.get(from..to)
}

/// What one side of one file is wanted for.
#[derive(Default)]
struct Wants {
    /// `moved_from` spans: (slot, start, len).
    moves: Vec<(usize, usize, usize)>,
    /// The symbol nodes that lie on this side.
    symbols: Vec<usize>,
    /// The `uses` edges with a span on this side, each once.
    uses: Vec<usize>,
    /// The clause nodes whose span is on this side.
    clauses: Vec<usize>,
}

/// The sides of the files that some check wants, by file index and side.
type Wanted = BTreeMap<(usize, SpanSide), Wants>;

/// The first node of `members`, all of one kind, language and name on one side of
/// one file, whose id is not `symbol_id` for any ordinal the text allows, or
/// `None` if each has one, or the hash budget ended first.
///
/// The ordinal is the number of definitions of that kind and name before the
/// node. The names of two definitions are two places in the text and do not
/// overlap, so there are at most `text / name` of them, and an ordinal below that
/// is the only kind there is. A group is searched once for all its nodes, so 20,000
/// functions named `new` cost 20,000 hashes and not 200 million.
fn wrong_id(
    model: &Model,
    members: &[usize],
    (kind, lang, name_hex): (SymKind, Language, &str),
    side: SpanSide,
    text_len: usize,
    budget: &mut usize,
) -> Option<usize> {
    let first = model.nodes.get(*members.first()?)?;
    let (name, path) = (unhex(name_hex)?, unhex(&first.path_bytes_hex)?);
    let bound = text_len.checked_div(name.len())?;
    let mut want: HashMap<&str, usize> = members
        .iter()
        .filter_map(|&i| Some((model.nodes.get(i)?.id.as_str(), i)))
        .collect();
    for ordinal in 0..u32::try_from(bound).unwrap_or(u32::MAX) {
        if want.is_empty() {
            return None;
        }
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        want.remove(symbol_id(lang, side, &path, kind, &name, ordinal).as_str());
    }
    want.values().min().copied()
}

/// The checks that read the text of a file, run with the blobs of step 4 and each
/// side of a file read once for all of them:
///
/// - `graph_move_bytes`: the old span and the new span of each item pair of a
///   `moved_from` edge hold the same bytes once ASCII white space is trimmed at
///   both ends (R71, R74), with the engine's own line starts and trim.
/// - `graph_symbol`: the range of a symbol node lies inside the lines of its side
///   of its file (`start + len` is at most the line count), and its id is
///   `symbol_id` of its own fields for some ordinal (see `wrong_id`; spent
///   hashes leave the rest to the recompute).
/// - `graph_clause`: the bytes of a clause node lie inside its side of its file,
///   and its span is the lines they are on (`check_clause_text`).
/// - `graph_uses_text`: for each evidence span of a `uses` edge, the line of the
///   span on the new side of its file holds the bytes of the name of the target.
///   For a removed target that is the old name, which a use that was not updated
///   still spells. The check proves that the bytes occur on that line, not that
///   the line is a use: a definition, a comment or a longer name that holds the
///   bytes passes, and the recompute is what knows the site. Each span is charged
///   the bytes read up to the end of the name, and the whole line when it is not
///   there, against `MAX_TEXT_SCAN`.
/// - `graph_wording`, the text: each modal word of a clause node is the entry it
///   names (`check_wording_text`). The gap between the two words of a form can
///   be as long as the node, and nodes may share a byte range, so the bytes read
///   to match a modal are charged against `MAX_TEXT_SCAN` too, and the check
///   ends with `scan budget` when it is spent.
///
/// A side whose blob is not reachable is skipped with what it holds: a symlink, a
/// submodule, an entry that lies about its object, a blob over `max_blob_bytes`.
/// An unreadable blob is `blob_unreadable`, as everywhere in step 4. It runs
/// after `check_graph`, which has bounded the nodes, the edges and the spans of
/// each (at most 32 pairs for a `moved_from` edge and 50,000 in all, at most 32
/// sites for a `uses` edge), put each span inside its hunk or in a changed file,
/// and decoded and bounded the name of each symbol, so nothing here allocates for
/// a number of the model but the lists of what is wanted, each at most the size of
/// the model's own.
pub(super) fn check_graph_bytes(repo: &Repo, model: &Model, opts: &Options) -> Result<(), Error> {
    let (mut hashes_left, mut scan_left) = caps();
    let homes = Homes::new(model);
    // (edge, item, old span, new span), and for each side of a file what wants
    // its bytes: for the pairs, (slot, start, len), slot 2p for old and 2p + 1 for
    // new.
    let mut pairs: Vec<(usize, usize, Span, Span)> = Vec::new();
    let mut wanted: Wanted = BTreeMap::new();
    for (i, e) in model.edges.iter().enumerate() {
        match e.kind {
            EdgeKind::MovedFrom => {
                for (k, pair) in e.evidence.as_chunks::<2>().0.iter().enumerate() {
                    let p = pairs.len();
                    for (slot, s) in [(2 * p, pair[0]), (2 * p + 1, pair[1])] {
                        wanted
                            .entry((s.file, s.side))
                            .or_default()
                            .moves
                            .push((slot, s.start, s.len));
                    }
                    pairs.push((i, k, pair[0], pair[1]));
                }
            }
            EdgeKind::Uses => {
                for s in e.evidence.iter().filter(|s| s.side == SpanSide::New) {
                    let uses = &mut wanted.entry((s.file, SpanSide::New)).or_default().uses;
                    if uses.last() != Some(&i) {
                        uses.push(i);
                    }
                }
            }
            _ => {}
        }
    }
    for (i, n) in model.nodes.iter().enumerate() {
        if let Some(s) = n.symbol.as_ref().filter(|_| n.kind != NodeKind::Doc)
            && let Some(file) = homes.of(&n.path_bytes_hex, s.side)
        {
            wanted.entry((file, s.side)).or_default().symbols.push(i);
        }
        if let Some(c) = n.clause.as_ref().filter(|_| n.kind == NodeKind::Clause) {
            wanted
                .entry((c.span.file, c.span.side))
                .or_default()
                .clauses
                .push(i);
        }
    }
    let node_at: HashMap<&str, usize> = model
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let mut hashes: Vec<Option<[u8; 32]>> = vec![None; pairs.len() * 2];
    for ((file, side), w) in wanted {
        let Some(f) = model.files.get(file) else {
            continue;
        };
        let (mode, oid) = match side {
            SpanSide::Old => (&f.old_mode, &f.old_oid),
            SpanSide::New => (&f.new_mode, &f.new_oid),
        };
        if is_special(f) || side_lies(repo, mode, oid, file)? {
            continue;
        }
        match side_size(repo, oid, file)? {
            Some((_, size)) if size <= opts.max_blob_bytes => {}
            _ => continue,
        }
        let blob = read_side(repo, oid, opts, file)?;
        let starts = line_starts(&blob);
        for (slot, start, len) in w.moves {
            let text = trimmed_lines(&blob, &starts, start, len);
            if text.is_empty() {
                let (edge, item, ..) = pairs[slot / 2];
                return Err(fail(
                    "graph_move_bytes",
                    format!("edge {edge}, item {item}: empty"),
                ));
            }
            hashes[slot] = Some(Sha256::digest(text).into());
        }

        // The range of each symbol, and the ids of those of one kind and name
        // together.
        let mut groups: BTreeMap<(SymKind, Language, &str), Vec<usize>> = BTreeMap::new();
        for &i in &w.symbols {
            let Some(s) = model.nodes.get(i).and_then(|n| n.symbol.as_ref()) else {
                continue;
            };
            if s.start
                .checked_add(s.len)
                .is_none_or(|end| end > starts.len())
            {
                return Err(fail("graph_symbol", format!("node {i}: past the file")));
            }
            groups
                .entry((s.symbol_kind, s.lang, s.name_bytes_hex.as_str()))
                .or_default()
                .push(i);
        }
        for (key, members) in groups {
            if let Some(i) = wrong_id(model, &members, key, side, blob.len(), &mut hashes_left) {
                return Err(fail("graph_symbol", format!("node {i}: id")));
            }
        }

        // The bytes and the lines of each clause.
        for &i in &w.clauses {
            if let Some(c) = model.nodes.get(i).and_then(|n| n.clause.as_ref()) {
                check_clause_text(i, c, &blob, &starts)?;
                check_wording_text(i, c, &blob, &mut scan_left)?;
            }
        }

        // The line of each use.
        for &e in &w.uses {
            let Some(edge) = model.edges.get(e) else {
                continue;
            };
            let name = node_at
                .get(edge.to.as_str())
                .and_then(|&t| model.nodes.get(t))
                .and_then(|t| t.symbol.as_ref())
                .and_then(|s| unhex(&s.name_bytes_hex));
            let Some(name) = name else {
                continue;
            };
            for (j, s) in edge.evidence.iter().enumerate() {
                if s.file != file || s.side != SpanSide::New {
                    continue;
                }
                let bad =
                    |what: &str| fail("graph_uses_text", format!("edge {e}, span {j}: {what}"));
                let Some(line) = line_at(&blob, &starts, s.start) else {
                    return Err(bad("line past the file"));
                };
                let found = find_end(line, &name);
                let cost = found.unwrap_or(line.len());
                if cost > scan_left {
                    return Err(bad("scan budget"));
                }
                scan_left -= cost;
                if found.is_none() {
                    return Err(bad("no name on the line"));
                }
            }
        }
    }
    for (p, &(edge, item, ..)) in pairs.iter().enumerate() {
        if let (Some(old), Some(new)) = (hashes[2 * p], hashes[2 * p + 1])
            && old != new
        {
            return Err(fail(
                "graph_move_bytes",
                format!("edge {edge}, item {item}"),
            ));
        }
    }
    Ok(())
}
