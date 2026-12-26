//! The change graph: nodes, edges and the provenance table (ADR 0024, R68 and
//! R69).
//!
//! Hunks are nodes by their `id` and are not repeated in `nodes`. An edge is a
//! fact about two hunks, or about a doc and a hunk. It never changes a hunk's id,
//! fingerprint, tier, flag or kind (P4). An edge cannot be built without a
//! provenance that its kind allows: `Edge::new` is the only way in.

use std::collections::BTreeSet;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::kinds::EditGroup;
use super::{ModelFile, ModelHunk};

/// The domain tag of a `doc` node id.
const DOC_DOMAIN: &[u8] = b"gov1";

/// The kind of a node other than a hunk. M1.5a has `doc` only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Doc,
}

/// Whether the file of a `doc` node changed in the diff (R72).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DocState {
    Unchanged,
    Modified,
    Deleted,
}

/// A node that is not a hunk. The fields serialize in the order declared here.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Node {
    pub kind: NodeKind,
    /// Lowercase hex SHA-256 from `doc_id`.
    pub id: String,
    /// `escape_text` of the path bytes.
    pub path: String,
    /// The exact path bytes, lowercase hex.
    pub path_bytes_hex: String,
    pub state: DocState,
}

/// The kind of an edge. The variants are declared in rank order (R68), so the
/// derived order is the sort order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    MovedFrom,
    SameEditAs,
    DeviatesFrom,
    Governs,
}

impl EdgeKind {
    /// The rank that orders edges (R68): `moved_from` 0, `same_edit_as` 1,
    /// `deviates_from` 2, `governs` 3.
    pub fn rank(self) -> u8 {
        match self {
            EdgeKind::MovedFrom => 0,
            EdgeKind::SameEditAs => 1,
            EdgeKind::DeviatesFrom => 2,
            EdgeKind::Governs => 3,
        }
    }
}

/// How an edge is known. There is no default (R69).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Deterministic,
    Approximate,
    Inferred,
}

/// Why a doc governs a hunk (R72). Present on `governs` edges only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Directory,
    Glob,
}

/// Which side of a file a span is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanSide {
    Old,
    New,
}

/// A run of lines of one side of one file: 0-based start and a count, like a
/// hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Span {
    /// Index into `files`.
    pub file: usize,
    pub side: SpanSide,
    pub start: usize,
    pub len: usize,
}

/// A fact that relates two nodes. Build one with `Edge::new`:
/// `non_exhaustive` stops a struct literal in another crate. The fields
/// serialize in the order declared here, and `scope` is left out when `None`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[non_exhaustive]
pub struct Edge {
    pub kind: EdgeKind,
    /// A hunk id, or a node id for the doc of a `governs` edge.
    pub from: String,
    pub to: String,
    pub provenance: Provenance,
    /// At most 64 spans.
    pub evidence: Vec<Span>,
    /// The exact number of evidence items before the cap.
    pub evidence_total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
}

/// The part of the graph the engine did not finish (R73). The codes are sorted
/// and have no repeats.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Graph {
    pub incomplete: Vec<String>,
}

/// The one table of which provenance a kind may claim (R69), shared by the
/// engine and the verifier.
pub fn provenance_allowed(kind: EdgeKind, provenance: Provenance) -> bool {
    match kind {
        EdgeKind::MovedFrom | EdgeKind::SameEditAs | EdgeKind::Governs => {
            provenance == Provenance::Deterministic
        }
        EdgeKind::DeviatesFrom => {
            matches!(
                provenance,
                Provenance::Deterministic | Provenance::Approximate
            )
        }
    }
}

impl Edge {
    /// Builds an edge, or `None` if it would be false by construction: `from`
    /// equals `to`, the provenance is not allowed for the kind, or `scope` is
    /// present on a kind other than `governs` (or absent on it).
    pub fn new(
        kind: EdgeKind,
        from: String,
        to: String,
        provenance: Provenance,
        evidence: Vec<Span>,
        evidence_total: usize,
        scope: Option<Scope>,
    ) -> Option<Edge> {
        if from == to
            || !provenance_allowed(kind, provenance)
            || scope.is_some() != (kind == EdgeKind::Governs)
        {
            return None;
        }
        Some(Edge {
            kind,
            from,
            to,
            provenance,
            evidence,
            evidence_total,
            scope,
        })
    }
}

/// The id of a `doc` node: lowercase hex SHA-256 over the domain `gov1`, then
/// the path bytes, each part framed by its length as `u64` little-endian
/// (ADR 0013).
pub fn doc_id(path: &[u8]) -> String {
    let mut sha = Sha256::new();
    for part in [DOC_DOMAIN, path] {
        sha.update((part.len() as u64).to_le_bytes());
        sha.update(part);
    }
    sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Sorts nodes by (kind rank, id) and edges by (kind rank, `from`, `to`), and
/// drops exact duplicates (R68).
pub fn finish(mut nodes: Vec<Node>, mut edges: Vec<Edge>) -> (Vec<Node>, Vec<Edge>) {
    // The derived orders put (kind, id) and (kind, from, to) first and then the
    // other fields, so an exact duplicate is adjacent after the sort.
    nodes.sort();
    nodes.dedup();
    edges.sort();
    edges.dedup();
    (nodes, edges)
}

/// The side a hunk's span lives on (R70, R72). The one function of the engine
/// and the verifier, so they cannot disagree about it.
///
/// A file with one side only has the span on it: the new side for an added
/// file, the old side for a deleted one, even when the hunk has no lines (a
/// binary, an empty file, a symlink or a submodule). A file with both sides has
/// it on the new side, or on the old side for a hunk that removes lines and adds
/// none. A hunk with no lines of a file with both sides is on the new side.
pub(crate) fn span_side(h: &ModelHunk, file: Option<&ModelFile>) -> SpanSide {
    let has = |hex: fn(&ModelFile) -> &Option<String>| file.is_some_and(|f| hex(f).is_some());
    let (old, new) = (
        has(|f| &f.old_path_bytes_hex),
        has(|f| &f.new_path_bytes_hex),
    );
    match (old, new) {
        (true, false) => SpanSide::Old,
        (false, true) => SpanSide::New,
        _ if h.new_len == 0 && h.old_len > 0 => SpanSide::Old,
        _ => SpanSide::New,
    }
}

/// The span a hunk covers, on the side `span_side` names.
pub(crate) fn hunk_span(h: &ModelHunk, files: &[ModelFile]) -> Span {
    let side = span_side(h, files.get(h.file));
    let (start, len) = match side {
        SpanSide::Old => (h.old_start, h.old_len),
        SpanSide::New => (h.new_start, h.new_len),
    };
    Span {
        file: h.file,
        side,
        start,
        len,
    }
}

/// The edges of the mechanical groups (R70): a star per group, not a clique.
///
/// The representative is the member with the smallest hunk `id` (by bytes).
/// Every other member gets `same_edit_as` to it, every deviant `deviates_from`
/// (`deterministic`), and every weak deviant `deviates_from` as `approximate`.
/// A hunk is in at most one role, the first of member, deviant, weak deviant,
/// and never has an edge to itself. A `HunkRef.hunk` that names no hunk is
/// skipped. The work is linear in the group sizes.
pub(crate) fn group_edges(
    groups: &[EditGroup],
    hunks: &[ModelHunk],
    files: &[ModelFile],
) -> Vec<Edge> {
    let mut edges = Vec::new();
    for g in groups {
        let rep = g
            .members
            .iter()
            .filter_map(|r| usize::try_from(r.hunk).ok())
            .filter(|&i| i < hunks.len())
            .min_by(|&a, &b| hunks[a].id.as_bytes().cmp(hunks[b].id.as_bytes()));
        let Some(rep) = rep else { continue };
        let rep_span = hunk_span(&hunks[rep], files);
        let mut seen = BTreeSet::from([rep]);
        let roles = [
            (&g.members, EdgeKind::SameEditAs, Provenance::Deterministic),
            (
                &g.deviants,
                EdgeKind::DeviatesFrom,
                Provenance::Deterministic,
            ),
            (
                &g.weak_deviants,
                EdgeKind::DeviatesFrom,
                Provenance::Approximate,
            ),
        ];
        for (refs, kind, provenance) in roles {
            for r in refs {
                let Ok(i) = usize::try_from(r.hunk) else {
                    continue;
                };
                if i >= hunks.len() || !seen.insert(i) {
                    continue;
                }
                let edge = Edge::new(
                    kind,
                    hunks[i].id.clone(),
                    hunks[rep].id.clone(),
                    provenance,
                    vec![hunk_span(&hunks[i], files), rep_span],
                    2,
                    None,
                );
                edges.extend(edge);
            }
        }
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Tier;
    use crate::model::kinds::HunkRef;
    use crate::model::{ChangeKind, ContentKind};
    use sha2::{Digest, Sha256};

    const KINDS: [EdgeKind; 4] = [
        EdgeKind::MovedFrom,
        EdgeKind::SameEditAs,
        EdgeKind::DeviatesFrom,
        EdgeKind::Governs,
    ];
    const PROVENANCES: [Provenance; 3] = [
        Provenance::Deterministic,
        Provenance::Approximate,
        Provenance::Inferred,
    ];

    /// The scope that fits a kind.
    fn fitting_scope(kind: EdgeKind) -> Option<Scope> {
        (kind == EdgeKind::Governs).then_some(Scope::Directory)
    }

    /// R69, written out by hand and not derived from the code under test.
    fn expected_allowed(kind: EdgeKind, p: Provenance) -> bool {
        match (kind, p) {
            (EdgeKind::DeviatesFrom, Provenance::Deterministic | Provenance::Approximate) => true,
            (EdgeKind::DeviatesFrom, Provenance::Inferred) => false,
            (_, Provenance::Deterministic) => true,
            (_, _) => false,
        }
    }

    fn span(file: usize, start: usize) -> Span {
        Span {
            file,
            side: SpanSide::New,
            start,
            len: 2,
        }
    }

    fn edge(kind: EdgeKind, from: &str, to: &str) -> Edge {
        Edge::new(
            kind,
            from.to_owned(),
            to.to_owned(),
            Provenance::Deterministic,
            vec![span(0, 0)],
            1,
            fitting_scope(kind),
        )
        .unwrap_or_else(|| panic!("a {kind:?} edge {from} to {to} must build"))
    }

    fn doc(id: &str) -> Node {
        Node {
            kind: NodeKind::Doc,
            id: id.to_owned(),
            path: "AGENTS.md".to_owned(),
            path_bytes_hex: "4147454e54532e6d64".to_owned(),
            state: DocState::Unchanged,
        }
    }

    #[test]
    fn an_edge_cannot_be_built_without_a_provenance_the_kind_allows() {
        for kind in KINDS {
            for p in PROVENANCES {
                let want = expected_allowed(kind, p);
                assert_eq!(provenance_allowed(kind, p), want, "{kind:?} {p:?}");
                let built = Edge::new(
                    kind,
                    "a".into(),
                    "b".into(),
                    p,
                    Vec::new(),
                    0,
                    fitting_scope(kind),
                );
                assert_eq!(built.is_some(), want, "{kind:?} {p:?}");
            }
        }
    }

    #[test]
    fn an_edge_from_a_node_to_itself_is_refused() {
        for kind in KINDS {
            let scope = fitting_scope(kind);
            let det = Provenance::Deterministic;
            assert!(
                Edge::new(kind, "a".into(), "b".into(), det, Vec::new(), 0, scope).is_some(),
                "{kind:?}: control"
            );
            assert!(
                Edge::new(kind, "a".into(), "a".into(), det, Vec::new(), 0, scope).is_none(),
                "{kind:?}: a self edge"
            );
        }
    }

    #[test]
    fn scope_is_only_for_governs() {
        let det = Provenance::Deterministic;
        for kind in KINDS {
            for scope in [None, Some(Scope::Directory), Some(Scope::Glob)] {
                let built = Edge::new(kind, "a".into(), "b".into(), det, Vec::new(), 0, scope);
                let fits = (kind == EdgeKind::Governs) == scope.is_some();
                assert_eq!(built.is_some(), fits, "{kind:?} {scope:?}");
            }
        }
    }

    fn reference_id(parts: &[&[u8]]) -> String {
        let mut sha = Sha256::new();
        for part in parts {
            sha.update((part.len() as u64).to_le_bytes());
            sha.update(part);
        }
        sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn doc_id_is_a_framed_hash() {
        // Fixed vectors, computed outside this crate with the layout of R68.
        assert_eq!(
            doc_id(b"AGENTS.md"),
            "b431e9f809902706ad134590cc0de496f57425961b2da319198ff86997ce68bb"
        );
        assert_eq!(
            doc_id(b"CLAUDE.md"),
            "8083df86b6a2942021784f8f6e78c0b752e752f8ea7871ef19615a5ba37ae14b"
        );
        assert_eq!(
            doc_id(b"d\xff/AGENTS.md"),
            "868acb20bac6064dbe7bff75db85df9904155c6291eafc1b76357592be3c69d9"
        );
        assert_eq!(
            doc_id(b""),
            "94fd92df7a1d67f4f5a4fbb98e25354473224422290740cc44491861d45b9104"
        );
        // The path is framed: the same bytes split into two parts differ.
        assert_ne!(
            doc_id(b"AGENTS.md"),
            reference_id(&[b"gov1", b"AGENTS", b".md"])
        );
        // The domain is framed too: no framing at all gives another id.
        let unframed: String = Sha256::digest(b"gov1AGENTS.md")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_ne!(doc_id(b"AGENTS.md"), unframed);
        assert_eq!(doc_id(b"AGENTS.md"), reference_id(&[b"gov1", b"AGENTS.md"]));
    }

    #[test]
    fn finish_sorts_by_rank_then_from_then_to_and_drops_duplicates() {
        let edges = vec![
            edge(EdgeKind::Governs, "d1", "h1"),
            edge(EdgeKind::SameEditAs, "h2", "h1"),
            edge(EdgeKind::MovedFrom, "h9", "h3"),
            edge(EdgeKind::MovedFrom, "h2", "h5"),
            edge(EdgeKind::MovedFrom, "h2", "h4"),
            edge(EdgeKind::DeviatesFrom, "h7", "h1"),
            // Exact duplicates, one of them not adjacent to its twin.
            edge(EdgeKind::MovedFrom, "h2", "h4"),
            edge(EdgeKind::MovedFrom, "h2", "h4"),
        ];
        let nodes = vec![doc("bb"), doc("aa"), doc("bb")];
        let (nodes, edges) = finish(nodes, edges);
        let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["aa", "bb"]);
        let keys: Vec<(u8, &str, &str)> = edges
            .iter()
            .map(|e| (e.kind.rank(), e.from.as_str(), e.to.as_str()))
            .collect();
        assert_eq!(
            keys,
            [
                (0, "h2", "h4"),
                (0, "h2", "h5"),
                (0, "h9", "h3"),
                (1, "h2", "h1"),
                (2, "h7", "h1"),
                (3, "d1", "h1"),
            ]
        );
    }

    #[test]
    fn an_edge_and_a_node_serialize_in_the_declared_order() {
        let g = Edge::new(
            EdgeKind::Governs,
            "d1".into(),
            "h1".into(),
            Provenance::Deterministic,
            vec![span(3, 7)],
            1,
            Some(Scope::Glob),
        )
        .expect("a governs edge builds");
        assert_eq!(
            serde_json::to_string(&g).expect("json"),
            concat!(
                r#"{"kind":"governs","from":"d1","to":"h1","provenance":"deterministic","#,
                r#""evidence":[{"file":3,"side":"new","start":7,"len":2}],"#,
                r#""evidence_total":1,"scope":"glob"}"#
            )
        );
        let m = edge(EdgeKind::MovedFrom, "h2", "h1");
        let json = serde_json::to_string(&m).expect("json");
        assert!(
            json.ends_with(r#""evidence_total":1}"#),
            "scope is skipped when None: {json}"
        );
        assert_eq!(
            serde_json::to_string(&doc("aa")).expect("json"),
            r#"{"kind":"doc","id":"aa","path":"AGENTS.md","path_bytes_hex":"4147454e54532e6d64","state":"unchanged"}"#
        );
        for (s, text) in [
            (DocState::Modified, "modified"),
            (DocState::Deleted, "deleted"),
        ] {
            assert_eq!(
                serde_json::to_string(&s).expect("json"),
                format!("\"{text}\"")
            );
        }
        assert_eq!(
            serde_json::to_string(&SpanSide::Old).expect("json"),
            "\"old\""
        );
        assert_eq!(
            serde_json::to_string(&Provenance::Approximate).expect("json"),
            "\"approximate\""
        );
        assert_eq!(
            serde_json::to_string(&Graph::default()).expect("json"),
            r#"{"incomplete":[]}"#
        );
    }

    // ---- group_edges (R70) ----

    /// A hunk of file `file` with the id `id`, new lines 10..14 and old lines
    /// 20..23.
    fn hunk(id: &str, file: usize) -> ModelHunk {
        ModelHunk {
            id: id.to_owned(),
            fingerprint: String::new(),
            file,
            old_start: 20,
            old_len: 3,
            new_start: 10,
            new_len: 4,
            change_kind: ChangeKind::Mechanical,
            content_kind: ContentKind::Code,
            tier: Tier::T2,
            flags: Vec::new(),
            confidence_milli: None,
        }
    }

    /// One modified file, with both sides, for each hunk of the list.
    fn files_for(hunks: &[ModelHunk]) -> Vec<ModelFile> {
        let hex = Some("612e7273".to_owned());
        hunks
            .iter()
            .map(|_| ModelFile {
                status: "modified".to_owned(),
                old_path: Some("a.rs".to_owned()),
                new_path: Some("a.rs".to_owned()),
                old_path_bytes_hex: hex.clone(),
                new_path_bytes_hex: hex.clone(),
                old_mode: Some("100644".to_owned()),
                new_mode: Some("100644".to_owned()),
                old_oid: None,
                new_oid: None,
                similarity_percent: None,
            })
            .collect()
    }

    fn at(hunk: usize, file: usize) -> HunkRef {
        HunkRef {
            file: u32::try_from(file).expect("file"),
            hunk: u32::try_from(hunk).expect("hunk"),
        }
    }

    fn group(members: &[usize], deviants: &[usize], weak: &[usize]) -> EditGroup {
        let r = |i: &usize| at(*i, *i);
        EditGroup {
            key: ([0; 32], [0; 32]),
            members: members.iter().map(r).collect(),
            deviants: deviants.iter().map(r).collect(),
            weak_deviants: weak.iter().map(r).collect(),
            files: 1,
            content_bytes: 1,
            confidence_milli: 600,
        }
    }

    /// Hunks `0..n` where the id of hunk `i` is `ids[i]`, each in its own file.
    fn hunks_with(ids: &[&str]) -> Vec<ModelHunk> {
        ids.iter().enumerate().map(|(i, id)| hunk(id, i)).collect()
    }

    /// (kind, from, to, provenance) of each edge, sorted.
    fn shape(edges: &[Edge]) -> Vec<(EdgeKind, String, String, Provenance)> {
        let mut v: Vec<_> = edges
            .iter()
            .map(|e| (e.kind, e.from.clone(), e.to.clone(), e.provenance))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_group_of_twelve_has_eleven_same_edit_as_edges_to_the_smallest_id() {
        // The smallest id, "h00", is at index 1, not 0 and not last.
        let ids: Vec<String> = (0..12)
            .map(|i| format!("h{:02}", (i * 7 + 5) % 12))
            .collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        assert_eq!(ids[1], "h00");
        let hunks = hunks_with(&ids);
        let members: Vec<usize> = (0..12).collect();
        let edges = group_edges(&[group(&members, &[], &[])], &hunks, &files_for(&hunks));
        assert_eq!(edges.len(), 11);
        let mut froms = Vec::new();
        for e in &edges {
            assert_eq!(e.kind, EdgeKind::SameEditAs);
            assert_eq!(e.to, "h00");
            assert_eq!(e.provenance, Provenance::Deterministic);
            assert_eq!(e.scope, None);
            froms.push(e.from.clone());
        }
        froms.sort();
        let want: Vec<String> = (1..12).map(|i| format!("h{i:02}")).collect();
        assert_eq!(froms, want);
    }

    #[test]
    fn the_representative_is_chosen_by_the_bytes_of_the_id() {
        // As bytes "h10" < "h9"; as numbers 9 < 10.
        let hunks = hunks_with(&["h9", "h10", "h8x"]);
        let edges = group_edges(&[group(&[0, 1, 2], &[], &[])], &hunks, &files_for(&hunks));
        assert_eq!(
            shape(&edges),
            [
                (
                    EdgeKind::SameEditAs,
                    "h8x".to_owned(),
                    "h10".to_owned(),
                    Provenance::Deterministic
                ),
                (
                    EdgeKind::SameEditAs,
                    "h9".to_owned(),
                    "h10".to_owned(),
                    Provenance::Deterministic
                ),
            ]
        );
    }

    #[test]
    fn a_deviant_has_one_deviates_from_edge_and_no_same_edit_as() {
        let hunks = hunks_with(&["b", "a", "c", "z"]);
        let edges = group_edges(&[group(&[0, 1, 2], &[3], &[])], &hunks, &files_for(&hunks));
        assert_eq!(edges.len(), 3, "two members and one deviant");
        let from_z: Vec<_> = edges.iter().filter(|e| e.from == "z").collect();
        assert_eq!(from_z.len(), 1);
        assert_eq!(from_z[0].kind, EdgeKind::DeviatesFrom);
        assert_eq!(from_z[0].to, "a");
        assert_eq!(from_z[0].provenance, Provenance::Deterministic);
        assert!(
            edges
                .iter()
                .filter(|e| e.kind == EdgeKind::SameEditAs)
                .all(|e| e.from != "z" && e.to != "z")
        );
    }

    #[test]
    fn a_weak_deviant_edge_is_approximate() {
        let hunks = hunks_with(&["b", "a", "z", "y"]);
        let edges = group_edges(&[group(&[0, 1], &[2], &[3])], &hunks, &files_for(&hunks));
        assert_eq!(
            shape(&edges),
            [
                (
                    EdgeKind::SameEditAs,
                    "b".to_owned(),
                    "a".to_owned(),
                    Provenance::Deterministic
                ),
                (
                    EdgeKind::DeviatesFrom,
                    "y".to_owned(),
                    "a".to_owned(),
                    Provenance::Approximate
                ),
                (
                    EdgeKind::DeviatesFrom,
                    "z".to_owned(),
                    "a".to_owned(),
                    Provenance::Deterministic
                ),
            ]
        );
    }

    #[test]
    fn two_groups_do_not_link() {
        let hunks = hunks_with(&["a1", "a2", "a3", "b1", "b2", "bd", "ad"]);
        let groups = [group(&[0, 1, 2], &[6], &[]), group(&[3, 4], &[5], &[])];
        let edges = group_edges(&groups, &hunks, &files_for(&hunks));
        assert_eq!(edges.len(), 2 + 1 + 1 + 1);
        for e in &edges {
            let side = |id: &str| id.chars().next();
            assert_eq!(side(&e.from), side(&e.to), "{} to {}", e.from, e.to);
        }
        let to_a1 = edges.iter().filter(|e| e.to == "a1").count();
        let to_b1 = edges.iter().filter(|e| e.to == "b1").count();
        assert_eq!((to_a1, to_b1), (3, 2));
    }

    #[test]
    fn a_group_of_one_member_has_no_same_edit_as_but_its_deviants_point_at_it() {
        let hunks = hunks_with(&["m", "d1", "d2"]);
        let edges = group_edges(&[group(&[0], &[1], &[2])], &hunks, &files_for(&hunks));
        assert_eq!(
            shape(&edges),
            [
                (
                    EdgeKind::DeviatesFrom,
                    "d1".to_owned(),
                    "m".to_owned(),
                    Provenance::Deterministic
                ),
                (
                    EdgeKind::DeviatesFrom,
                    "d2".to_owned(),
                    "m".to_owned(),
                    Provenance::Approximate
                ),
            ]
        );
    }

    #[test]
    fn the_evidence_is_the_two_hunk_spans() {
        let mut hunks = hunks_with(&["a", "b", "c", "d"]);
        // Hunk 2 has no new lines: its span is on the old side.
        hunks[2].new_len = 0;
        hunks[2].new_start = 0;
        let edges = group_edges(&[group(&[0, 1, 2], &[3], &[])], &hunks, &files_for(&hunks));
        let by_from = |id: &str| {
            edges
                .iter()
                .find(|e| e.from == id)
                .unwrap_or_else(|| panic!("no edge from {id}"))
        };
        let new_span = |file: usize| Span {
            file,
            side: SpanSide::New,
            start: 10,
            len: 4,
        };
        for (id, file) in [("b", 1), ("d", 3)] {
            let e = by_from(id);
            assert_eq!(e.evidence, [new_span(file), new_span(0)], "{id}");
            assert_eq!(e.evidence_total, 2, "{id}");
        }
        let e = by_from("c");
        assert_eq!(
            e.evidence,
            [
                Span {
                    file: 2,
                    side: SpanSide::Old,
                    start: 20,
                    len: 3
                },
                new_span(0)
            ]
        );
        assert_eq!(e.evidence_total, 2);
    }

    #[test]
    fn a_hunk_in_two_roles_is_emitted_once_and_never_to_itself() {
        // Hunk 1 is a member, a deviant and a weak deviant; hunk 2 is a deviant
        // and a weak deviant; hunk 0 (the representative) is listed as a deviant
        // too; hunk 3 is listed twice as a member.
        let hunks = hunks_with(&["a", "b", "c", "d"]);
        let g = group(&[0, 1, 3, 3], &[1, 2, 0], &[1, 2]);
        let edges = group_edges(&[g], &hunks, &files_for(&hunks));
        for e in &edges {
            assert_ne!(e.from, e.to);
        }
        assert_eq!(
            shape(&edges),
            [
                (
                    EdgeKind::SameEditAs,
                    "b".to_owned(),
                    "a".to_owned(),
                    Provenance::Deterministic
                ),
                (
                    EdgeKind::SameEditAs,
                    "d".to_owned(),
                    "a".to_owned(),
                    Provenance::Deterministic
                ),
                (
                    EdgeKind::DeviatesFrom,
                    "c".to_owned(),
                    "a".to_owned(),
                    Provenance::Deterministic
                ),
            ]
        );
    }

    #[test]
    fn a_group_without_members_has_no_edges_and_a_bad_index_is_skipped() {
        let hunks = hunks_with(&["a", "b"]);
        assert!(group_edges(&[group(&[], &[1], &[])], &hunks, &files_for(&hunks)).is_empty());
        assert!(group_edges(&[], &hunks, &files_for(&hunks)).is_empty());
        // An index past the end names no hunk: no panic, no edge for it.
        let edges = group_edges(&[group(&[0, 1, 7], &[9], &[])], &hunks, &files_for(&hunks));
        assert_eq!(edges.len(), 1);
        assert_eq!((edges[0].from.as_str(), edges[0].to.as_str()), ("b", "a"));
    }

    #[test]
    fn the_span_side_follows_the_file_and_then_the_lines() {
        let both = files_for(&[hunk("a", 0)]).remove(0);
        let added = ModelFile {
            old_path_bytes_hex: None,
            ..both.clone()
        };
        let deleted = ModelFile {
            new_path_bytes_hex: None,
            ..both.clone()
        };
        let with = |old_len: usize, new_len: usize| ModelHunk {
            old_len,
            new_len,
            ..hunk("a", 0)
        };
        // (file, old_len, new_len, side)
        let table = [
            (Some(&added), 0, 0, SpanSide::New),
            (Some(&added), 0, 3, SpanSide::New),
            (Some(&deleted), 0, 0, SpanSide::Old),
            (Some(&deleted), 3, 0, SpanSide::Old),
            (Some(&both), 0, 0, SpanSide::New),
            (Some(&both), 3, 0, SpanSide::Old),
            (Some(&both), 3, 2, SpanSide::New),
            (Some(&both), 0, 2, SpanSide::New),
            // A hunk whose file is not in the list: the lines decide.
            (None, 3, 0, SpanSide::Old),
            (None, 0, 0, SpanSide::New),
        ];
        for (file, old_len, new_len, want) in table {
            let got = span_side(&with(old_len, new_len), file);
            assert_eq!(got, want, "{old_len} old lines, {new_len} new lines");
        }
    }
}
