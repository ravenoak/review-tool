//! The graph checks of the verifier (ADR 0017, ADR 0024, R74).
//!
//! `check_graph` reads the model alone. It runs before any blob is read, and
//! it reads every count before it walks or allocates for what the count
//! measures: edges, nodes, the entries of `graph.incomplete`, and the spans of
//! an edge. The model is hostile, so a list that is longer than the engine
//! could have made is refused by its length. `check_move_bytes` is the one
//! check that reads blobs, and it runs after the per-file checks of step 4, so
//! the hunks its spans lie in were validated against the same blobs.
//!
//! Whether an edge or a node should exist, and `graph.incomplete`, are the
//! recompute's to say.

use std::collections::{BTreeMap, HashMap};

use sha2::{Digest, Sha256};

use super::*;
use crate::escape_text;
use crate::model::governs::MAX_DOCS_PER_HUNK;
use crate::model::graph::{
    DocState, Edge, EdgeKind, MAX_SYMBOL_EDGES, NodeKind, Span, SpanSide, doc_id,
    provenance_allowed, span_side,
};
use crate::model::items::{MAX_EVIDENCE_ITEMS, MAX_MOVE_ITEMS, trimmed_lines};
use crate::model::uses::{MAX_EDGES_PER_NODE_DIR, MAX_EVIDENCE_SITES};
use crate::model::whitespace::line_starts;

/// The codes `graph.incomplete` may hold (R73, R81), in order.
const KNOWN_INCOMPLETE: [&str; 16] = [
    "bad_object",
    "dir_entries",
    "docs_per_hunk",
    "move_items",
    "symbols_links",
    "symbols_names",
    "symbols_nodes",
    "symbols_walk",
    "uses_bytes",
    "uses_candidates",
    "uses_edges",
    "uses_edges_per_node",
    "uses_files",
    "uses_parse_budget",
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
fn edge_cap(model: &Model) -> usize {
    let symbols = model
        .nodes
        .iter()
        .filter(|n| n.kind != NodeKind::Doc)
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
}

/// Most item pairs of all `moved_from` edges together: each pair spends two of
/// the `MAX_MOVE_ITEMS` items the engine keeps (R71).
const MAX_PAIRS: usize = MAX_MOVE_ITEMS / 2;

/// The spans that want the bytes of one side of a file: `(slot, start, len)`.
type Wanted = BTreeMap<(usize, SpanSide), Vec<(usize, usize, usize)>>;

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
/// `graph_provenance`, `graph_endpoint`, `graph_span` and `graph_doc`.
///
/// Linear in the nodes, the edges and their spans, each of which is bounded
/// before it is walked. The work holds no allocation sized by a model value but
/// one flag for each node and two lookups over the hunks and files already in
/// memory.
pub(super) fn check_graph(model: &Model) -> Result<(), Error> {
    let (nodes, edges) = (&model.nodes, &model.edges);

    // Counts first.
    let cap = edge_cap(model);
    if edges.len() > cap {
        return Err(fail(
            "graph_span",
            format!("{} edges, at most {cap}", edges.len()),
        ));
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
        // `defines` is from a hunk to a changed symbol and `uses` is from a
        // changed or an affected symbol to a changed symbol. `scope` belongs to
        // `governs` alone.
        let governs = e.kind == EdgeKind::Governs;
        let defines = e.kind == EdgeKind::Defines;
        if e.scope.is_some() != governs {
            return Err(fail("graph_endpoint", format!("edge {i}: scope")));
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
        } else if uses {
            node_of(
                &e.from,
                &[NodeKind::ChangedSymbol, NodeKind::AffectedSymbol],
                "from",
            )?;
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
    check_symbols(model)
}

/// `graph_doc`: each node is used by an edge, its path text is the escape of its
/// path bytes, and the fields that fit its kind are present. A `doc` node's id is
/// the hash of its path bytes, and its state follows the files (R72). A symbol
/// node has its R77 fields, and its state is one of the symbol ones; whether its
/// id, name and range are right is the recompute's until Task 34 adds
/// `graph_symbol`.
fn check_docs(model: &Model, used: &[bool]) -> Result<(), Error> {
    if model.nodes.is_empty() {
        return Ok(());
    }
    // The files by the exact bytes of their old path. A path belongs to one
    // file (step 2), and both spellings are lowercase hex, so equal text is
    // equal bytes.
    let by_old: HashMap<&str, &ModelFile> = model
        .files
        .iter()
        .filter_map(|f| Some((f.old_path_bytes_hex.as_deref()?, f)))
        .collect();
    for (i, n) in model.nodes.iter().enumerate() {
        let bad = |what: &str| fail("graph_doc", format!("node {i}: {what}"));
        if !used.get(i).copied().unwrap_or(false) {
            return Err(bad("no edge"));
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
            if n.symbol.is_none() || !fits {
                return Err(bad("symbol fields"));
            }
            continue;
        }
        if n.symbol.is_some() {
            return Err(bad("symbol fields on a doc"));
        }
        if n.id != doc_id(&bytes) {
            return Err(bad("id"));
        }
        let state = match by_old.get(n.path_bytes_hex.as_str()) {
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

/// RED stub (Task 34): fails closed on a model that has a symbol node.
fn check_symbols(model: &Model) -> Result<(), Error> {
    if model.nodes.iter().any(|n| n.kind != NodeKind::Doc) {
        return Err(fail("graph_symbol", "not built"));
    }
    Ok(())
}

// The work the blob stage may spend (R80). Tests lower them.
#[cfg(test)]
thread_local! {
    static CAPS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((MAX_ID_HASHES, MAX_TEXT_SCAN)) };
}

/// The most SHA-256 hashes the search for the ordinal of a symbol id may spend in
/// all. Past it the id is left to the recompute.
const MAX_ID_HASHES: usize = 200_000;

/// The most bytes of lines the `graph_uses_text` search may read in all.
const MAX_TEXT_SCAN: usize = 256 * 1024 * 1024;

/// `(id hashes, scan bytes)`, or what a test set.
#[allow(dead_code)]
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

/// RED stub (Task 34): finds nothing.
pub(super) fn find_end(_hay: &[u8], _needle: &[u8]) -> Option<usize> {
    None
}

/// `graph_move_bytes`: the old span and the new span of each item pair of a
/// `moved_from` edge hold the same bytes once ASCII white space is trimmed at
/// both ends (R71, R74). The bytes come from the blobs, each read once for a
/// file side, with the engine's own line starts and trim.
///
/// A side whose blob is not reachable is skipped, and the pair with it: a
/// symlink, a submodule, an entry that lies about its object, a blob over
/// `max_blob_bytes`. An unreadable blob is `blob_unreadable`, as everywhere in
/// step 4. It runs after `check_graph`, which has bounded the number of spans
/// (at most 32 pairs for an edge, 50,000 in all) and put each inside a hunk.
pub(super) fn check_graph_bytes(repo: &Repo, model: &Model, opts: &Options) -> Result<(), Error> {
    // RED stub (Task 34): fails closed on a `uses` edge that has evidence.
    if model
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Uses && !e.evidence.is_empty())
    {
        return Err(fail("graph_uses_text", "not built"));
    }
    // (edge, item, old span, new span), and for each side of a file the spans
    // that want its bytes: (slot, start, len), slot 2p for old and 2p + 1 for
    // new.
    let mut pairs: Vec<(usize, usize, Span, Span)> = Vec::new();
    let mut wanted: Wanted = BTreeMap::new();
    for (i, e) in model.edges.iter().enumerate() {
        if e.kind != EdgeKind::MovedFrom {
            continue;
        }
        for (k, pair) in e.evidence.as_chunks::<2>().0.iter().enumerate() {
            let p = pairs.len();
            for (slot, s) in [(2 * p, pair[0]), (2 * p + 1, pair[1])] {
                wanted
                    .entry((s.file, s.side))
                    .or_default()
                    .push((slot, s.start, s.len));
            }
            pairs.push((i, k, pair[0], pair[1]));
        }
    }
    let mut hashes: Vec<Option<[u8; 32]>> = vec![None; pairs.len() * 2];
    for ((file, side), spans) in wanted {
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
        for (slot, start, len) in spans {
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
