//! The change graph: nodes, edges and the provenance table (ADR 0024, R68 and
//! R69).
//!
//! Hunks are nodes by their `id` and are not repeated in `nodes`. An edge is a
//! fact about two hunks, or about a doc and a hunk. It never changes a hunk's id,
//! fingerprint, tier, flag or kind (P4). An edge cannot be built without a
//! provenance that its kind allows: `Edge::new` is the only way in.

use serde::Serialize;
use sha2::{Digest, Sha256};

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

/// A fact that relates two nodes. Build one with `Edge::new`: the private
/// `sealed` field stops a struct literal outside this module. The fields
/// serialize in the order declared here, and `scope` is left out when `None`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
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
    #[serde(skip)]
    sealed: (),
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
            sealed: (),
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

#[cfg(test)]
mod tests {
    use super::*;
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
}
