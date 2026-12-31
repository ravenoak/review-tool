//! The change graph: nodes, edges and the provenance table (ADR 0024, R68 and
//! R69).
//!
//! Hunks are nodes by their `id` and are not repeated in `nodes`. An edge is a
//! fact about two hunks, or about a doc and a hunk. It never changes a hunk's id,
//! fingerprint, tier, flag or kind (P4). An edge cannot be built without a
//! provenance that its kind allows: `Edge::new` is the only way in.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::changed::{Changes, FileChanged, SymState, Via};
use super::governs::FilePaths;
use super::kinds::EditGroup;
use super::moves::Side;
use super::symbols::Symbols;
use super::uses::Target;
use super::{ModelFile, ModelHunk};
use crate::escape_text;

pub use super::language::Language;
pub use super::markdown::{BlockKind, Container};
pub(crate) use super::symbols::MAX_NAME_BYTES;
pub use super::symbols::SymKind;

/// The domain tag of a `doc` node id.
const DOC_DOMAIN: &[u8] = b"gov1";

/// The domain tag of a symbol node id (R77).
const SYMBOL_DOMAIN: &[u8] = b"sym1";

/// The domain tag of a `test` node id (R82).
const TEST_DOMAIN: &[u8] = b"tst1";

/// The most `changed_symbol` nodes a model has (R77). Past it no more are made
/// and `graph.incomplete` says `symbols_nodes`.
pub(crate) const MAX_SYMBOL_NODES: usize = 20_000;

/// The most `defines` edges a model has. R78 caps the edges of `defines` and
/// `uses` together at 100,000, and `defines` comes first in the order, so it
/// takes the room first. Past it no more are made and `graph.incomplete` says
/// `symbols_links`.
pub(crate) const MAX_SYMBOL_EDGES: usize = 100_000;

#[cfg(test)]
thread_local! {
    /// The caps a test runs the stage with, on this thread, in place of
    /// `MAX_SYMBOL_NODES` and `MAX_SYMBOL_EDGES`: a test cannot afford the real
    /// ones for every case.
    pub(crate) static SYMBOL_NODES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_SYMBOL_NODES) };
    pub(crate) static SYMBOL_EDGES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_SYMBOL_EDGES) };
}

pub(crate) fn symbol_node_cap() -> usize {
    #[cfg(test)]
    return SYMBOL_NODES.with(|c| c.get());
    #[cfg(not(test))]
    MAX_SYMBOL_NODES
}

/// The most `defines` and `uses` edges together, or what a test set.
pub(crate) fn symbol_edge_cap() -> usize {
    #[cfg(test)]
    return SYMBOL_EDGES.with(|c| c.get());
    #[cfg(not(test))]
    MAX_SYMBOL_EDGES
}

/// The kind of a node other than a hunk, in the order of the rank that sorts
/// them (R77, R82): `doc` 0, `changed_symbol` 1, `affected_symbol` 2, `test` 3,
/// `clause` 4 (M3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Doc,
    ChangedSymbol,
    AffectedSymbol,
    /// A test file, or the in-file tests of a source file (R82). Its JSON is
    /// the one of a `doc` node: `state` is `unchanged`, `modified` or `added`.
    Test,
    /// A clause of a changed governance Markdown file (M3.1): a heading or a
    /// block of it that meets a changed line of its side. `state` is `added`
    /// for a clause of the head side and `removed` for one of the base side.
    Clause,
}

#[cfg(test)]
impl NodeKind {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[NodeKind] = &[
        NodeKind::Doc,
        NodeKind::ChangedSymbol,
        NodeKind::AffectedSymbol,
        NodeKind::Test,
        NodeKind::Clause,
    ];
}

/// The state of a node. A `doc` node is `unchanged`, `modified` or `deleted`
/// (R72): whether its file changed in the diff. A symbol node is `added`,
/// `modified` or `removed` when it is a changed symbol and `unchanged` when it
/// is an affected one (R77). The name is the M1.5a one, kept so the doc tests
/// keep reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DocState {
    Unchanged,
    Modified,
    Deleted,
    /// A changed symbol that is new (R76). Symbol nodes only.
    Added,
    /// A changed symbol that is gone (R76). Symbol nodes only.
    Removed,
}

#[cfg(test)]
impl DocState {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[DocState] = &[
        DocState::Unchanged,
        DocState::Modified,
        DocState::Deleted,
        DocState::Added,
        DocState::Removed,
    ];
}

/// The fields a symbol node adds to a doc node's (R77). They serialize after
/// `state`, in this order, and are left out of a doc node.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub struct SymbolFields {
    /// `escape_text` of the name bytes.
    pub name: String,
    /// The exact name bytes, lowercase hex.
    pub name_bytes_hex: String,
    pub symbol_kind: SymKind,
    pub lang: Language,
    /// The side of the file the symbol or clause is on: `new`, or `old` for a
    /// removed one.
    pub side: SpanSide,
    /// The 0-based line offset and the line count of the definition on `side`.
    pub start: usize,
    pub len: usize,
}

/// The fields a clause node adds to a doc node's (M3.1). They serialize after
/// `state`, in this order, and are left out of a doc node and a symbol node.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub struct ClauseFields {
    /// The side of the file the symbol or clause is on: `new`, or `old` for a
    /// removed one.
    pub side: SpanSide,
    pub block_kind: BlockKind,
    /// The list items, quotes and footnote definitions around the clause,
    /// outermost first.
    pub containers: Vec<Container>,
    /// The text of each heading above the clause, outermost first, at most 6:
    /// `escape_text` of at most 256 source bytes of each.
    pub heading_path: Vec<String>,
    /// The source bytes `heading_path` was made from, one lowercase hex string
    /// for each entry: the heading text, cut to at most 256 bytes on a
    /// character boundary.
    pub heading_path_hex: Vec<String>,
    /// `true` when any heading above the clause was cut. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub heading_cut: Option<bool>,
    /// Lowercase hex SHA-256 of the text of the clause with each run of white
    /// space made one space.
    pub text_digest: String,
    /// The lines of the clause on `side`.
    pub span: Span,
    /// Where the clause lies in the file's bytes on `side`.
    pub byte_start: usize,
    pub byte_len: usize,
    /// The modal words of the clause and, for a clause that changed, how its
    /// wording changed (M3.3). Present on a heading, paragraph or table-row
    /// clause that has a modal word or a class, and absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Wording")]
    pub wording: Option<Wording>,
}

/// A class of change in the wording of a clause (M3.3). A class says where a
/// modal word moved on the lexicon scale (`docs/lexicon.md`), that one appeared
/// or went, or that the scope words changed. It is a statement about the words
/// (P3), not about their effect. The variants are declared in rank order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WordingClass {
    /// The head clause has a modal word that the base does not: the clause has
    /// no partner, or its partner has none, or the head has more of them.
    Added,
    /// The base clause has a modal word that the head does not: the clause has
    /// no partner, or its partner has none, or the head has fewer of them.
    Removed,
    /// A modal word moved up the lexicon scale.
    Strengthened,
    /// A modal word moved down the lexicon scale.
    Weakened,
    /// Both clauses have a modal word and the condition words, the quantifier
    /// words or the code spans differ.
    Rescoped,
    /// A modal word changed polarity at equal force (`MUST` to `MUST NOT`).
    Reversed,
}

impl WordingClass {
    /// The place of the class in a sorted list: `added` 0, `removed` 1,
    /// `strengthened` 2, `weakened` 3, `rescoped` 4, `reversed` 5.
    pub fn rank(self) -> u8 {
        self as u8
    }
}

#[cfg(test)]
impl WordingClass {
    /// Every variant, for the schema tests. `schema::tests` checks the list
    /// against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[WordingClass] = &[
        WordingClass::Added,
        WordingClass::Removed,
        WordingClass::Strengthened,
        WordingClass::Weakened,
        WordingClass::Rescoped,
        WordingClass::Reversed,
    ];
}

/// A rule of the lexicon doc that fired for a clause (M3.3), by its id in
/// `docs/lexicon.md`. The variants are declared in rank order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WordingRule {
    /// The head clause has modal words and the base side has none.
    Add,
    /// The base clause has modal words and the head side has none.
    Remove,
    /// The two clauses have as many modal words, paired by byte order, and a
    /// word of the head is higher on the scale than its pair.
    Up,
    /// As `up`, with a word of the head lower on the scale than its pair.
    Down,
    /// The counts differ and the highest force of the head is higher.
    UpMax,
    /// The counts differ and the highest force of the head is lower.
    DownMax,
    /// The head has more modal words and the highest force is equal.
    AddModal,
    /// The head has fewer modal words and the highest force is equal.
    RemoveModal,
    /// The modal words are paired by order, and one changed polarity at equal
    /// force.
    Flip,
    /// The condition words of the two clauses differ.
    ScopeCondition,
    /// The quantifier words of the two clauses differ.
    ScopeQuantifier,
    /// The text inside a code span of one clause is not a substring of the whole
    /// text of the other clause, in ASCII lower case. Both texts are read as they
    /// are, with nothing masked (#186).
    ScopeReference,
}

impl WordingRule {
    /// The place of the rule in a sorted list, in declaration order.
    pub fn rank(self) -> u8 {
        self as u8
    }
}

#[cfg(test)]
impl WordingRule {
    /// Every variant, for the schema tests. `schema::tests` checks the list
    /// against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[WordingRule] = &[
        WordingRule::Add,
        WordingRule::Remove,
        WordingRule::Up,
        WordingRule::Down,
        WordingRule::UpMax,
        WordingRule::DownMax,
        WordingRule::AddModal,
        WordingRule::RemoveModal,
        WordingRule::Flip,
        WordingRule::ScopeCondition,
        WordingRule::ScopeQuantifier,
        WordingRule::ScopeReference,
    ];
}

/// A modal word of a clause (M3.3): where it is and which entry of the lexicon
/// it is. It holds no text of the file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub struct Modal {
    /// The byte offset of the word in the file on the side of the node.
    pub start: usize,
    /// The length of the word in bytes.
    pub len: usize,
    /// The id of the lexicon entry, such as `caps.must` or `lc.never`. The
    /// verifier checks it against the table of the lexicon.
    pub entry: String,
    /// How sure the lexicon is that the word is a modal word, in thousandths.
    pub confidence_milli: u16,
}

/// The bytes that are evidence for a scope rule (M3.3): a scope word or a code
/// span of one clause that the other clause lacks. It holds no text of the file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub struct WordingSignal {
    /// The scope rule the bytes are evidence for.
    pub rule: WordingRule,
    /// The side of the file the bytes are on: `old` for the base clause, `new`
    /// for the head clause.
    pub side: SpanSide,
    /// The byte offset in the file on `side`.
    pub start: usize,
    /// The length in bytes.
    pub len: usize,
}

/// The wording of a clause (M3.3). A matched pair holds the classes on its head
/// node; the base node of the pair holds its modal words only. A clause that has
/// no partner holds `added` (head side) or `removed` (base side) when it has a
/// modal word. A class says where a word moved on the lexicon scale and is no
/// verdict (P3).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub struct Wording {
    /// The classes, sorted, without repeats. Empty on a node that has modal
    /// words and no class.
    pub classes: Vec<WordingClass>,
    /// Every rule that fired, sorted, without repeats.
    pub rules: Vec<WordingRule>,
    /// The lowest confidence among the modal words of the node and, for a pair,
    /// of its partner, in thousandths. Present exactly when `classes` is not
    /// empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "u16")]
    pub confidence_milli: Option<u16>,
    /// The modal words of this node's own text, in byte order, at most 16.
    pub modals: Vec<Modal>,
    /// `true` when the clause has more than 16 modal words. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub modals_cut: Option<bool>,
    /// The evidence of a `rescoped` class, at most 16. Empty for every other
    /// class.
    pub signals: Vec<WordingSignal>,
}

/// A node that is not a hunk. The fields serialize in the order declared here.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub struct Node {
    pub kind: NodeKind,
    /// Lowercase hex SHA-256 from `doc_id`, `symbol_id`, `test_id` or `clause_id`.
    pub id: String,
    /// `escape_text` of the path bytes.
    pub path: String,
    /// The exact path bytes, lowercase hex.
    pub path_bytes_hex: String,
    pub state: DocState,
    /// Present on a symbol node, absent on a doc node (R77).
    #[serde(flatten)]
    pub symbol: Option<SymbolFields>,
    /// Present on a clause node, absent on the others (M3.1).
    #[serde(flatten)]
    pub clause: Option<ClauseFields>,
}

/// The kind of an edge. The variants are declared in rank order (R68), so the
/// derived order is the sort order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    MovedFrom,
    SameEditAs,
    DeviatesFrom,
    Governs,
    /// A hunk to a changed symbol it lies on (R77).
    Defines,
    /// A symbol to a changed symbol it mentions (R78). No stage emits it yet.
    Uses,
    /// A test node to a hunk of the source file it may cover (R82). Never
    /// called "covers": it says a name or an import points at the file.
    LikelyCovers,
    /// A hunk to a clause of a changed governance Markdown file whose lines meet
    /// the hunk's lines on the clause's side (M3.1).
    InClause,
    /// A head clause to the base clause it is a match of (M3.2). It carries a
    /// `matched` field, which no other kind has.
    ClauseMatches,
}

#[cfg(test)]
impl EdgeKind {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[EdgeKind] = &[
        EdgeKind::MovedFrom,
        EdgeKind::SameEditAs,
        EdgeKind::DeviatesFrom,
        EdgeKind::Governs,
        EdgeKind::Defines,
        EdgeKind::Uses,
        EdgeKind::LikelyCovers,
        EdgeKind::InClause,
        EdgeKind::ClauseMatches,
    ];
}

impl EdgeKind {
    /// The rank that orders edges (R68, R77, R82): `moved_from` 0,
    /// `same_edit_as` 1, `deviates_from` 2, `governs` 3, `defines` 4, `uses` 5,
    /// `likely_covers` 6, `in_clause` 7, `clause_matches` 8.
    pub fn rank(self) -> u8 {
        match self {
            EdgeKind::MovedFrom => 0,
            EdgeKind::SameEditAs => 1,
            EdgeKind::DeviatesFrom => 2,
            EdgeKind::Governs => 3,
            EdgeKind::Defines => 4,
            EdgeKind::Uses => 5,
            EdgeKind::LikelyCovers => 6,
            EdgeKind::InClause => 7,
            EdgeKind::ClauseMatches => 8,
        }
    }
}

/// How an edge is known. There is no default (R69).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Deterministic,
    Approximate,
    Inferred,
}

#[cfg(test)]
impl Provenance {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[Provenance] = &[
        Provenance::Deterministic,
        Provenance::Approximate,
        Provenance::Inferred,
    ];
}

/// Why a doc governs a hunk (R72). Present on `governs` edges only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Directory,
    Glob,
}

#[cfg(test)]
impl Scope {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[Scope] = &[Scope::Directory, Scope::Glob];
}

/// Which side of a file a span is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpanSide {
    Old,
    New,
}

#[cfg(test)]
impl SpanSide {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[SpanSide] = &[SpanSide::Old, SpanSide::New];
}

impl SpanSide {
    /// The text that serializes and enters a symbol id (R77).
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            SpanSide::Old => "old",
            SpanSide::New => "new",
        }
    }
}

/// A run of lines of one side of one file: 0-based start and a count, like a
/// hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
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
    #[schemars(with = "Scope")]
    pub scope: Option<Scope>,
    /// How the two clauses of a `clause_matches` edge were paired. Present on
    /// that kind and on no other (M3.2).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "ClauseMatch")]
    pub matched: Option<ClauseMatch>,
}

/// Which pass of the matcher paired two clauses (M3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClauseVia {
    /// The section, with everything in it, is equal on both sides, except the
    /// marks of its heading: its level, or setext against ATX style. A heading
    /// pair of that kind has `text_equal` false.
    SectionExact,
    /// The kind and the normalized text are equal.
    BlockExact,
    /// The same bold lead-in, or the same first cell of a table row.
    Label,
    /// The words are alike (Dice score at least 0.5), or a heading in a section
    /// that corresponds.
    BlockSimilar,
}

#[cfg(test)]
impl ClauseVia {
    /// Every variant, for the schema tests. `schema::tests` checks the list
    /// against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[ClauseVia] = &[
        ClauseVia::SectionExact,
        ClauseVia::BlockExact,
        ClauseVia::Label,
        ClauseVia::BlockSimilar,
    ];
}

/// Where a matched clause went (M3.2). A statement about position, not about
/// meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClauseRelation {
    InPlace,
    /// In a section that does not correspond to the one it was in.
    Moved,
    /// In the corresponding section, off the longest run that kept its order.
    Reordered,
}

#[cfg(test)]
impl ClauseRelation {
    /// Every variant, for the schema tests. `schema::tests` checks the list
    /// against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[ClauseRelation] = &[
        ClauseRelation::InPlace,
        ClauseRelation::Moved,
        ClauseRelation::Reordered,
    ];
}

/// How a `clause_matches` edge paired its two clauses (M3.2). It is a statement
/// about text and position (P3): no field says the two mean the same, or that
/// one is better.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub struct ClauseMatch {
    pub via: ClauseVia,
    /// The Dice score of the words of the two clauses in thousandths, 0 to 1000.
    /// 1000 exactly when `text_equal`.
    pub similarity_milli: u16,
    /// The two texts are equal once white space is collapsed (equal
    /// `text_digest`). A clause that was only re-wrapped has this true.
    pub text_equal: bool,
    pub relation: ClauseRelation,
    /// Paired by order among equal clauses (or equal sections) that nothing
    /// told apart: more than one on either side with the same kind and text, on
    /// the same section path (for sections: the same subtree hash and path), or
    /// the duplicates that the last exact pass pairs by document order. Some
    /// leftovers of a group of duplicates are not flagged (#177).
    pub ambiguous: bool,
}

/// What the test-links stage checked for one source file, and what it could not
/// do (R83). It says how far the search for tests went. It is not line
/// coverage. `checked` and `incomplete` are sorted and have no repeats, and each
/// entry is in the closed set below. `links` is the number of test nodes linked
/// to a hunk of the file, at most 16.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct TestLinks {
    pub checked: Vec<String>,
    pub incomplete: Vec<String>,
    pub links: usize,
}

/// The tiers `TestLinks::checked` may name (R83), sorted.
pub(crate) const TEST_LINKS_CHECKED: [&str; 3] = ["import", "in_file", "name"];

/// The reasons `TestLinks::incomplete` may name (R83), sorted.
pub(crate) const TEST_LINKS_INCOMPLETE: [&str; 8] = [
    "bad_object",
    "dir_entries",
    "import_unsupported",
    "imports_truncated",
    "read_bytes",
    "read_files",
    "test_ranges_truncated",
    "tests_truncated",
];

/// The most `likely_covers` edges into one hunk (R82, R86): a source file has
/// at most 16 test nodes, and each links every hunk of it.
pub(crate) const MAX_COVERS_PER_HUNK: usize = 16;

/// The most `likely_covers` edges in all (R82).
pub(crate) const MAX_COVERS_EDGES: usize = 100_000;

/// The most `test` nodes in a model (R82). Past it no more are made and
/// `graph.incomplete` says `test_link_edges`.
pub(crate) const MAX_TEST_NODES: usize = 20_000;

/// The part of the graph the engine did not finish (R73). The codes are sorted
/// and have no repeats.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Graph {
    pub incomplete: Vec<String>,
}

/// The one table of which provenance a kind may claim (R69), shared by the
/// engine and the verifier.
pub fn provenance_allowed(kind: EdgeKind, provenance: Provenance) -> bool {
    match kind {
        EdgeKind::Defines => matches!(
            provenance,
            Provenance::Deterministic | Provenance::Approximate
        ),
        // Never deterministic: a name is not a binding (R78).
        EdgeKind::Uses => matches!(provenance, Provenance::Approximate | Provenance::Inferred),
        // A name or an import points at the file: never a proof (R82).
        EdgeKind::LikelyCovers => {
            matches!(provenance, Provenance::Approximate | Provenance::Inferred)
        }
        // Equal text is a fact of the parse. A pair by words is an approximation.
        // Never inferred. `Edge::build` ties the choice to `text_equal` (M3.2).
        EdgeKind::ClauseMatches => matches!(
            provenance,
            Provenance::Deterministic | Provenance::Approximate
        ),
        // The clause is on the lines of the hunk: a fact of the parse (M3.1).
        EdgeKind::MovedFrom | EdgeKind::SameEditAs | EdgeKind::Governs | EdgeKind::InClause => {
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
    /// present on a kind other than `governs` (or absent on it). A
    /// `clause_matches` edge has a `matched` field and is built with
    /// `Edge::new_match`, so `new` refuses that kind.
    pub fn new(
        kind: EdgeKind,
        from: String,
        to: String,
        provenance: Provenance,
        evidence: Vec<Span>,
        evidence_total: usize,
        scope: Option<Scope>,
    ) -> Option<Edge> {
        Edge::build(
            kind,
            from,
            to,
            provenance,
            evidence,
            evidence_total,
            scope,
            None,
        )
    }

    /// Builds a `clause_matches` edge from a head clause to a base clause, or
    /// `None` (M3.2). The evidence is one span of the base clause (old side) and
    /// one of the head clause (new side).
    pub fn new_match(
        from: String,
        to: String,
        provenance: Provenance,
        evidence: Vec<Span>,
        matched: ClauseMatch,
    ) -> Option<Edge> {
        let total = evidence.len();
        Edge::build(
            EdgeKind::ClauseMatches,
            from,
            to,
            provenance,
            evidence,
            total,
            None,
            Some(matched),
        )
    }

    /// The one place that decides whether an edge is false by construction.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        kind: EdgeKind,
        from: String,
        to: String,
        provenance: Provenance,
        evidence: Vec<Span>,
        evidence_total: usize,
        scope: Option<Scope>,
        matched: Option<ClauseMatch>,
    ) -> Option<Edge> {
        if from == to
            || !provenance_allowed(kind, provenance)
            || scope.is_some() != (kind == EdgeKind::Governs)
            || matched.is_some() != (kind == EdgeKind::ClauseMatches)
        {
            return None;
        }
        if let Some(m) = matched {
            // One span of the base clause, then one of the head clause. The
            // provenance is `deterministic` exactly when the text is equal, and
            // the score is 1000 exactly then.
            let one_each = matches!(
                evidence.as_slice(),
                [a, b] if a.side == SpanSide::Old && b.side == SpanSide::New
            );
            let fits = one_each
                && evidence_total == 2
                && m.similarity_milli <= 1000
                && (m.similarity_milli == 1000) == m.text_equal
                && (provenance == Provenance::Deterministic) == m.text_equal;
            if !fits {
                return None;
            }
        }
        Some(Edge {
            kind,
            from,
            to,
            provenance,
            evidence,
            evidence_total,
            scope,
            matched,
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

/// What a `test` node stands for (R82).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestKind {
    /// A test file: `tests/a.rs`, `test_a.py`.
    File,
    /// The in-file tests of a source file: `#[cfg(test)]` and `#[test]`.
    InFile,
}

/// The id of a `test` node (R82): lowercase hex SHA-256 over the domain `tst1`,
/// then one kind byte (0 for a test file, 1 for the in-file tests of a source
/// file, the raw byte and not the digit), then the path bytes, each part framed
/// by its length as `u64` little-endian (ADR 0013). The kind is in the hash, so
/// the tests of one path under the two kinds are two nodes.
pub fn test_id(kind: TestKind, path: &[u8]) -> String {
    let kind = [match kind {
        TestKind::File => 0u8,
        TestKind::InFile => 1u8,
    }];
    let mut sha = Sha256::new();
    for part in [TEST_DOMAIN, &kind[..], path] {
        sha.update((part.len() as u64).to_le_bytes());
        sha.update(part);
    }
    sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The id of a symbol node (R77): lowercase hex SHA-256 over the domain `sym1`,
/// then the language, the side, the path bytes, the symbol kind, the name bytes
/// and the ordinal, each part framed by its length as `u64` little-endian. The
/// ordinal is the number of definitions of equal (kind, name) before this one in
/// that file and side, as four `u32` little-endian bytes. No line, offset or
/// clock enters an id.
pub fn symbol_id(
    lang: Language,
    side: SpanSide,
    path: &[u8],
    kind: SymKind,
    name: &[u8],
    ordinal: u32,
) -> String {
    let mut sha = Sha256::new();
    let ordinal = ordinal.to_le_bytes();
    let parts: [&[u8]; 7] = [
        SYMBOL_DOMAIN,
        lang.as_str().as_bytes(),
        side.as_str().as_bytes(),
        path,
        kind.as_str().as_bytes(),
        name,
        &ordinal,
    ];
    for part in parts {
        sha.update((part.len() as u64).to_le_bytes());
        sha.update(part);
    }
    sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The nodes and `defines` edges of the changed symbols (R77), and the
/// `graph.incomplete` codes that cut them.
#[derive(Debug, Default)]
pub(crate) struct SymbolGraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub incomplete: Vec<&'static str>,
    /// The changed symbols that have a node, in the order of `nodes`: what a
    /// `uses` edge can point at (R78).
    pub targets: Vec<Target>,
    /// What the scan of the unchanged files spent of the read counters: files and
    /// bytes (R79). The test-links stage reads from what is left (R85).
    pub reads: (usize, u64),
}

/// The ordinal of every definition of `symbols` among the definitions of equal
/// (kind, name) before it, in the order of the walk (R77). `src` holds the names.
pub(crate) fn ordinals(symbols: &Symbols, src: &[u8]) -> Vec<u32> {
    let mut seen: BTreeMap<(SymKind, &[u8]), u32> = BTreeMap::new();
    symbols
        .defs
        .iter()
        .map(|d| {
            let name = src
                .get(d.name.start as usize..d.name.end as usize)
                .unwrap_or_default();
            let n = seen.entry((d.kind, name)).or_insert(0);
            let ordinal = *n;
            *n = n.saturating_add(1);
            ordinal
        })
        .collect()
}

/// One `changed_symbol` node for each changed symbol of each path, and one
/// `defines` edge from each hunk that changed it (R77).
///
/// The files come in file order and each file's symbols in definition order, so
/// a cap keeps a prefix of that order. Paths that share a blob pair share their
/// `Changes`, but a node belongs to a path: its id and its `path` are the
/// path's own (the old path for a removed symbol), and the caps count every
/// node. A symbol gets a node only with an edge, so no node is unused.
///
/// Work: one pass over the definitions of each distinct pair and side for the
/// ordinals (cached by pair), then at most `MAX_SYMBOL_NODES` nodes and
/// `MAX_SYMBOL_EDGES` edges. Nothing is sized by a count in the model, and a
/// hunk, definition or name that points nowhere is skipped.
pub(crate) fn defines_edges(
    changed: &[FileChanged],
    hunks: &[ModelHunk],
    files: &[ModelFile],
    paths: &[FilePaths],
) -> SymbolGraph {
    let mut out = SymbolGraph::default();
    for fc in changed {
        if fc.changes.names_skipped {
            out.incomplete.push("symbols_names");
        }
        if fc.changes.cut {
            out.incomplete.push("symbols_links");
        }
    }
    let (node_cap, edge_cap) = (symbol_node_cap(), symbol_edge_cap());
    // The ordinals of a pair's side, by the address of its shared `Changes` and
    // whether it is the old side. Looked up only, never walked.
    let mut seen: HashMap<(*const Changes, bool), Vec<u32>> = HashMap::new();
    'files: for fc in changed {
        let Some(&(old_path, new_path)) = paths.get(fc.file as usize) else {
            continue;
        };
        for ch in &fc.changes.changed {
            let removed = ch.side == Side::Removed;
            let (symbols, src, path, side) = if removed {
                (
                    fc.old_symbols.as_deref(),
                    &fc.old_src,
                    old_path,
                    SpanSide::Old,
                )
            } else {
                (
                    fc.new_symbols.as_deref(),
                    &fc.new_src,
                    new_path,
                    SpanSide::New,
                )
            };
            let (Some(symbols), Some(path)) = (symbols, path) else {
                continue;
            };
            let Some(def) = symbols.defs.get(ch.def as usize) else {
                continue;
            };
            let Some(name) = src.get(def.name.start as usize..def.name.end as usize) else {
                continue;
            };
            if out.nodes.len() >= node_cap {
                out.incomplete.push("symbols_nodes");
                break 'files;
            }
            if out.edges.len() >= edge_cap {
                out.incomplete.push("symbols_links");
                break 'files;
            }
            let ordinal = seen
                .entry((Rc::as_ptr(&fc.changes), removed))
                .or_insert_with(|| ordinals(symbols, src))
                .get(ch.def as usize)
                .copied()
                .unwrap_or(0);
            let id = symbol_id(fc.lang, side, path, def.kind, name, ordinal);
            let mut made = Vec::new();
            for &(hunk, via) in &ch.hunks {
                if out.edges.len() + made.len() >= edge_cap {
                    out.incomplete.push("symbols_links");
                    break;
                }
                let at = (fc.hunk_base as usize).saturating_add(hunk as usize);
                let Some(h) = hunks.get(at).filter(|h| h.file == fc.file as usize) else {
                    continue;
                };
                // A hunk on the definition's own lines is a fact of the parse.
                // A hunk tied by the header or decoration rule is a rule (R76).
                let provenance = match via {
                    Via::Overlap => Provenance::Deterministic,
                    Via::Header | Via::Decoration => Provenance::Approximate,
                };
                made.extend(Edge::new(
                    EdgeKind::Defines,
                    h.id.clone(),
                    id.clone(),
                    provenance,
                    vec![hunk_span(h, files)],
                    1,
                    None,
                ));
            }
            if made.is_empty() {
                continue;
            }
            out.edges.append(&mut made);
            out.targets.push(Target {
                name: name.to_vec(),
                kind: def.kind,
                id: id.clone(),
            });
            out.nodes.push(Node {
                kind: NodeKind::ChangedSymbol,
                id,
                path: escape_text(path),
                path_bytes_hex: hex(path),
                state: match ch.state {
                    SymState::Added => DocState::Added,
                    SymState::Removed => DocState::Removed,
                    SymState::Modified => DocState::Modified,
                },
                symbol: Some(SymbolFields {
                    name: escape_text(name),
                    name_bytes_hex: hex(name),
                    symbol_kind: def.kind,
                    lang: fc.lang,
                    side,
                    start: def.first_row as usize,
                    len: (def.last_row as usize)
                        .saturating_sub(def.first_row as usize)
                        .saturating_add(1),
                }),
                clause: None,
            });
        }
    }
    out.incomplete.sort_unstable();
    out.incomplete.dedup();
    out
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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
            symbol: None,
            clause: None,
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

    // ---- `clause_matches` (M3.2, Task 53) ---------------------------------------

    fn one_of(side: SpanSide, start: usize) -> Span {
        Span {
            file: 0,
            side,
            start,
            len: 1,
        }
    }

    /// A match with equal text, or one with a Dice score.
    fn matched(text_equal: bool) -> ClauseMatch {
        ClauseMatch {
            via: if text_equal {
                ClauseVia::BlockExact
            } else {
                ClauseVia::BlockSimilar
            },
            similarity_milli: if text_equal { 1000 } else { 640 },
            text_equal,
            relation: ClauseRelation::InPlace,
            ambiguous: false,
        }
    }

    fn match_edge(p: Provenance, m: ClauseMatch) -> Option<Edge> {
        Edge::new_match(
            "h".repeat(64),
            "b".repeat(64),
            p,
            vec![one_of(SpanSide::Old, 2), one_of(SpanSide::New, 3)],
            m,
        )
    }

    #[test]
    fn clause_matches_has_rank_8_after_in_clause() {
        assert_eq!(EdgeKind::InClause.rank(), 7);
        assert_eq!(EdgeKind::ClauseMatches.rank(), 8);
        assert!(EdgeKind::InClause < EdgeKind::ClauseMatches);
        let ranks: Vec<u8> = EdgeKind::ALL.iter().map(|k| k.rank()).collect();
        assert_eq!(ranks, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(
            serde_json::to_value(EdgeKind::ClauseMatches).expect("json"),
            serde_json::json!("clause_matches")
        );
    }

    /// R69 for the new kind, written out by hand: a pair with equal text is a
    /// fact, a pair by words is an approximation, and nothing is inferred.
    #[test]
    fn clause_matches_allows_deterministic_and_approximate_and_not_inferred() {
        for (p, want) in [
            (Provenance::Deterministic, true),
            (Provenance::Approximate, true),
            (Provenance::Inferred, false),
        ] {
            assert_eq!(
                provenance_allowed(EdgeKind::ClauseMatches, p),
                want,
                "{p:?}"
            );
        }
    }

    #[test]
    fn a_match_with_equal_text_is_deterministic_and_one_by_words_is_approximate() {
        let equal = match_edge(Provenance::Deterministic, matched(true)).expect("equal text");
        assert_eq!(equal.kind, EdgeKind::ClauseMatches);
        assert_eq!(equal.provenance, Provenance::Deterministic);
        assert_eq!(equal.evidence_total, 2);
        assert_eq!(equal.scope, None);
        assert_eq!(equal.matched, Some(matched(true)));
        let fuzzy = match_edge(Provenance::Approximate, matched(false)).expect("by words");
        assert_eq!(fuzzy.provenance, Provenance::Approximate);
        assert_eq!(fuzzy.matched, Some(matched(false)));
    }

    #[test]
    fn provenance_is_deterministic_if_and_only_if_the_text_is_equal() {
        // The two that fit (a control: a stub that refuses all would pass below).
        assert!(match_edge(Provenance::Deterministic, matched(true)).is_some());
        assert!(match_edge(Provenance::Approximate, matched(false)).is_some());
        for (p, m) in [
            (Provenance::Approximate, matched(true)),
            (Provenance::Deterministic, matched(false)),
            (Provenance::Inferred, matched(true)),
            (Provenance::Inferred, matched(false)),
        ] {
            assert!(match_edge(p, m).is_none(), "{p:?} {m:?}");
        }
    }

    #[test]
    fn a_score_of_1000_is_text_equal_and_text_equal_is_a_score_of_1000() {
        let mut m = matched(true);
        m.similarity_milli = 999;
        assert!(match_edge(Provenance::Deterministic, m).is_none());
        let mut m = matched(false);
        m.similarity_milli = 1000;
        assert!(match_edge(Provenance::Approximate, m).is_none());
        let mut m = matched(false);
        m.similarity_milli = 999;
        assert!(match_edge(Provenance::Approximate, m).is_some(), "control");
        m.similarity_milli = 1001;
        assert!(match_edge(Provenance::Approximate, m).is_none());
        m.similarity_milli = u16::MAX;
        assert!(match_edge(Provenance::Approximate, m).is_none());
    }

    #[test]
    fn a_match_edge_shows_one_old_span_then_one_new_span() {
        let (old, new) = (one_of(SpanSide::Old, 2), one_of(SpanSide::New, 3));
        let m = matched(true);
        let build = |evidence: Vec<Span>| {
            Edge::new_match(
                "h".repeat(64),
                "b".repeat(64),
                Provenance::Deterministic,
                evidence,
                m,
            )
        };
        assert!(build(vec![old, new]).is_some(), "control");
        for (what, evidence) in [
            ("none", vec![]),
            ("one", vec![old]),
            ("new first", vec![new, old]),
            ("two old", vec![old, old]),
            ("two new", vec![new, new]),
            ("three", vec![old, new, new]),
        ] {
            assert!(build(evidence).is_none(), "{what}");
        }
    }

    #[test]
    fn edge_new_refuses_the_match_kind_and_build_refuses_a_matched_field_elsewhere() {
        let ev = vec![one_of(SpanSide::Old, 2), one_of(SpanSide::New, 3)];
        // `new` has no `matched`: a `clause_matches` edge without it is false.
        for p in PROVENANCES {
            assert!(
                Edge::new(
                    EdgeKind::ClauseMatches,
                    "a".into(),
                    "b".into(),
                    p,
                    ev.clone(),
                    2,
                    None,
                )
                .is_none(),
                "{p:?}"
            );
        }
        // A `matched` field on any other kind is false, whatever its provenance.
        for kind in EdgeKind::ALL
            .iter()
            .copied()
            .filter(|k| *k != EdgeKind::ClauseMatches)
        {
            for p in PROVENANCES {
                let built = Edge::build(
                    kind,
                    "a".into(),
                    "b".into(),
                    p,
                    ev.clone(),
                    2,
                    fitting_scope(kind),
                    Some(matched(p == Provenance::Deterministic)),
                );
                assert!(built.is_none(), "{kind:?} {p:?}");
            }
        }
        // `scope` is for `governs` alone, on a match edge too.
        assert!(
            Edge::build(
                EdgeKind::ClauseMatches,
                "a".into(),
                "b".into(),
                Provenance::Deterministic,
                ev.clone(),
                2,
                Some(Scope::Glob),
                Some(matched(true)),
            )
            .is_none()
        );
        // An edge from a node to itself.
        assert!(
            Edge::new_match(
                "a".into(),
                "a".into(),
                Provenance::Deterministic,
                ev,
                matched(true)
            )
            .is_none()
        );
    }

    #[test]
    fn the_other_kinds_write_no_matched_key_and_a_match_edge_writes_the_fields_in_order() {
        let plain = edge(EdgeKind::InClause, "a", "b");
        assert_eq!(plain.matched, None);
        let json = serde_json::to_string(&plain).expect("json");
        assert!(!json.contains("matched"), "{json}");
        let m = match_edge(Provenance::Approximate, matched(false)).expect("a match edge");
        let json = serde_json::to_string(&m).expect("json");
        let keys = [
            "\"kind\":\"clause_matches\"",
            "\"provenance\":\"approximate\"",
            "\"evidence\"",
            "\"matched\":{\"via\":\"block_similar\",\"similarity_milli\":640,\"text_equal\":false,\"relation\":\"in_place\",\"ambiguous\":false}",
        ];
        let at: Vec<usize> = keys
            .iter()
            .map(|k| json.find(k).unwrap_or_else(|| panic!("no {k} in {json}")))
            .collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{json}");
        assert!(!json.contains("scope"), "{json}");
    }

    #[test]
    fn the_wording_enums_have_their_json_names_and_ranks_in_declaration_order() {
        let classes = [
            "added",
            "removed",
            "strengthened",
            "weakened",
            "rescoped",
            "reversed",
        ];
        assert_eq!(WordingClass::ALL.len(), classes.len());
        for (i, (class, name)) in WordingClass::ALL.iter().zip(classes).enumerate() {
            assert_eq!(
                serde_json::to_value(class).expect("json"),
                serde_json::json!(name)
            );
            assert_eq!(usize::from(class.rank()), i, "{name}");
        }
        let rules = [
            "add",
            "remove",
            "up",
            "down",
            "up_max",
            "down_max",
            "add_modal",
            "remove_modal",
            "flip",
            "scope_condition",
            "scope_quantifier",
            "scope_reference",
        ];
        assert_eq!(WordingRule::ALL.len(), rules.len());
        for (i, (rule, name)) in WordingRule::ALL.iter().zip(rules).enumerate() {
            assert_eq!(
                serde_json::to_value(rule).expect("json"),
                serde_json::json!(name)
            );
            assert_eq!(usize::from(rule.rank()), i, "{name}");
        }
        // The derived order is the rank, so a sorted list is in rank order.
        assert!(WordingClass::ALL.windows(2).all(|w| w[0] < w[1]));
        assert!(WordingRule::ALL.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn a_wording_writes_its_fields_in_order_and_leaves_out_the_two_optional_ones() {
        let mut w = Wording {
            classes: vec![WordingClass::Weakened],
            rules: vec![WordingRule::Down],
            confidence_milli: Some(600),
            modals: vec![Modal {
                start: 4,
                len: 4,
                entry: "caps.must".to_owned(),
                confidence_milli: 1000,
            }],
            modals_cut: Some(true),
            signals: vec![WordingSignal {
                rule: WordingRule::ScopeCondition,
                side: SpanSide::Old,
                start: 9,
                len: 2,
            }],
        };
        assert_eq!(
            serde_json::to_string(&w).expect("json"),
            concat!(
                "{\"classes\":[\"weakened\"],\"rules\":[\"down\"],\"confidence_milli\":600,",
                "\"modals\":[{\"start\":4,\"len\":4,\"entry\":\"caps.must\",\"confidence_milli\":1000}],",
                "\"modals_cut\":true,",
                "\"signals\":[{\"rule\":\"scope_condition\",\"side\":\"old\",\"start\":9,\"len\":2}]}"
            )
        );
        w.confidence_milli = None;
        w.modals_cut = None;
        let json = serde_json::to_string(&w).expect("json");
        assert!(!json.contains("confidence_milli\":6") && !json.contains("modals_cut"));
        assert!(json.starts_with("{\"classes\":[\"weakened\"],\"rules\":[\"down\"],\"modals\":["));
    }

    #[test]
    fn the_new_enums_have_their_json_names() {
        for (via, name) in [
            (ClauseVia::SectionExact, "section_exact"),
            (ClauseVia::BlockExact, "block_exact"),
            (ClauseVia::Label, "label"),
            (ClauseVia::BlockSimilar, "block_similar"),
        ] {
            assert_eq!(
                serde_json::to_value(via).expect("json"),
                serde_json::json!(name)
            );
        }
        for (rel, name) in [
            (ClauseRelation::InPlace, "in_place"),
            (ClauseRelation::Moved, "moved"),
            (ClauseRelation::Reordered, "reordered"),
        ] {
            assert_eq!(
                serde_json::to_value(rel).expect("json"),
                serde_json::json!(name)
            );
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
                test_links: None,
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

/// Symbol nodes, ids and `defines` edges (M1.5b Task 31, R77).
#[cfg(test)]
mod symbol_tests {
    use std::rc::Rc;

    use super::*;
    use crate::config::Tier;
    use crate::linediff::diff_lines;
    use crate::model::changed::{
        Changed, Changes, HunkRange, MAX_LINKS, SymState, Via, changed_symbols,
    };
    use crate::model::facts::walk_cap;
    use crate::model::moves::Side;
    use crate::model::symbols::{self, Def, Symbols};
    use crate::model::{ChangeKind, ContentKind};
    use crate::parse::{Limits, Parsers, Verdict};

    const RS: Language = Language::Rust;
    const PY: Language = Language::Python;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn reference_id(parts: &[&[u8]]) -> String {
        let mut sha = Sha256::new();
        for part in parts {
            sha.update((part.len() as u64).to_le_bytes());
            sha.update(part);
        }
        sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn parse(lang: Language, src: &[u8]) -> Option<Rc<Symbols>> {
        let (verdict, _, got) = Parsers::new().parse_with(lang, src, Limits::DEFAULT, |t| {
            symbols::collect(lang, t, src, walk_cap(src.len()), usize::MAX)
        });
        if verdict != Verdict::Clean {
            return None;
        }
        got.flatten().map(|(s, _)| Rc::new(s))
    }

    /// The engine's inputs for one pair of texts seen at several paths: one
    /// `FileChanged` for each, with its own hunks, as `build_model` makes them.
    struct Case {
        changed: Vec<FileChanged>,
        hunks: Vec<ModelHunk>,
        files: Vec<ModelFile>,
        paths: Vec<Vec<u8>>,
    }

    impl Case {
        /// `old` is `None` for an added file and `new` for a deleted one. A path
        /// is the new path, or the old one for a deleted file.
        fn new(lang: Language, paths: &[&str], old: Option<&str>, new: Option<&str>) -> Case {
            let (o, n) = (old.unwrap_or("").as_bytes(), new.unwrap_or("").as_bytes());
            let (os, ns) = (parse(lang, o), parse(lang, n));
            let hunk_list = diff_lines(o, n);
            let to = |x: usize| u32::try_from(x).unwrap();
            let ranges: Vec<HunkRange> = hunk_list
                .iter()
                .enumerate()
                .map(|(i, h)| HunkRange {
                    index: to(i),
                    old_start: to(h.old_start),
                    old_len: to(h.old_len),
                    new_start: to(h.new_start),
                    new_len: to(h.new_len),
                })
                .collect();
            let changes = Rc::new(changed_symbols(
                lang,
                old.and(os.as_deref()),
                new.and(ns.as_deref()),
                o,
                n,
                &ranges,
                MAX_LINKS,
            ));
            let (mut changed, mut hunks, mut files) = (Vec::new(), Vec::new(), Vec::new());
            for (i, p) in paths.iter().enumerate() {
                changed.push(FileChanged {
                    file: to(i),
                    hunk_base: to(hunks.len()),
                    lang,
                    changes: Rc::clone(&changes),
                    old_symbols: old.and(os.clone()),
                    new_symbols: new.and(ns.clone()),
                    old_src: Rc::new(o.to_vec()),
                    new_src: Rc::new(n.to_vec()),
                    idents_cut: false,
                });
                let h = hex(p.as_bytes());
                files.push(ModelFile {
                    status: match (old, new) {
                        (None, _) => "added",
                        (_, None) => "deleted",
                        _ => "modified",
                    }
                    .to_owned(),
                    old_path: old.map(|_| (*p).to_owned()),
                    new_path: new.map(|_| (*p).to_owned()),
                    old_path_bytes_hex: old.map(|_| h.clone()),
                    new_path_bytes_hex: new.map(|_| h.clone()),
                    old_mode: None,
                    new_mode: None,
                    old_oid: None,
                    new_oid: None,
                    similarity_percent: None,
                    test_links: None,
                });
                for (j, lh) in hunk_list.iter().enumerate() {
                    hunks.push(ModelHunk {
                        id: format!("hunk-{i}-{j}"),
                        fingerprint: String::new(),
                        file: i,
                        old_start: lh.old_start,
                        old_len: lh.old_len,
                        new_start: lh.new_start,
                        new_len: lh.new_len,
                        change_kind: ChangeKind::Edit,
                        content_kind: ContentKind::Code,
                        tier: Tier::T2,
                        flags: Vec::new(),
                        confidence_milli: None,
                    });
                }
            }
            Case {
                changed,
                hunks,
                files,
                paths: paths.iter().map(|p| p.as_bytes().to_vec()).collect(),
            }
        }

        fn run(&self) -> SymbolGraph {
            let paths: Vec<FilePaths> = self
                .changed
                .iter()
                .zip(&self.paths)
                .map(|(_, p)| (Some(p.as_slice()), Some(p.as_slice())))
                .collect();
            defines_edges(&self.changed, &self.hunks, &self.files, &paths)
        }
    }

    fn rs(old: &str, new: &str) -> SymbolGraph {
        Case::new(RS, &["src/lib.rs"], Some(old), Some(new)).run()
    }

    /// Puts the caps back when it drops.
    struct Caps;

    impl Caps {
        fn set(nodes: usize, edges: usize) -> Caps {
            SYMBOL_NODES.with(|c| c.set(nodes));
            SYMBOL_EDGES.with(|c| c.set(edges));
            Caps
        }
    }

    impl Drop for Caps {
        fn drop(&mut self) {
            SYMBOL_NODES.with(|c| c.set(MAX_SYMBOL_NODES));
            SYMBOL_EDGES.with(|c| c.set(MAX_SYMBOL_EDGES));
        }
    }

    // ---- ids ----

    #[test]
    fn symbol_id_is_a_framed_hash() {
        let id = |path: &[u8], name: &[u8], n: u32| {
            symbol_id(RS, SpanSide::New, path, SymKind::Function, name, n)
        };
        // Fixed vectors, computed outside this crate with the layout of R77.
        assert_eq!(
            id(b"src/lib.rs", b"alpha", 0),
            "a299598a4239d2ed0e1be6d4f5c1bbaabdb744a0e27fa6d8b3c08e27ff703d5c"
        );
        assert_eq!(
            id(b"src/lib.rs", b"alpha", 1),
            "2e87fcd116fae36948de77e695ee6d9d4f3a13b700fe936fda614144717a32f7"
        );
        assert_eq!(
            symbol_id(PY, SpanSide::Old, b"d\xff/a.py", SymKind::Class, b"K", 2),
            "cc4f2ccde03dff6f94501aef6f244f2b2c702736e3e0771178392718de3ccbbf"
        );
        // Two inputs whose concatenation is equal differ.
        assert_ne!(id(b"ab", b"c", 0), id(b"a", b"bc", 0));
        assert_ne!(id(b"a", b"bc", 0), id(b"abc", b"", 0));
        // Every part enters the hash: the domain is `sym1` and the ordinal is
        // four little-endian bytes.
        let parts: [&[u8]; 7] = [
            b"sym1",
            b"rust",
            b"new",
            b"src/lib.rs",
            b"function",
            b"alpha",
            &0u32.to_le_bytes(),
        ];
        assert_eq!(id(b"src/lib.rs", b"alpha", 0), reference_id(&parts));
        // Another domain is another id.
        let mut other = parts;
        other[0] = b"gov1";
        assert_ne!(reference_id(&other), id(b"src/lib.rs", b"alpha", 0));
        let other_lang = symbol_id(
            PY,
            SpanSide::New,
            b"src/lib.rs",
            SymKind::Function,
            b"alpha",
            0,
        );
        assert_ne!(other_lang, id(b"src/lib.rs", b"alpha", 0));
        let other_side = symbol_id(
            RS,
            SpanSide::Old,
            b"src/lib.rs",
            SymKind::Function,
            b"alpha",
            0,
        );
        assert_ne!(other_side, id(b"src/lib.rs", b"alpha", 0));
        let other_kind = symbol_id(RS, SpanSide::New, b"src/lib.rs", SymKind::Type, b"alpha", 0);
        assert_ne!(other_kind, id(b"src/lib.rs", b"alpha", 0));
    }

    #[test]
    fn the_ordinal_separates_same_named_definitions() {
        // Two functions named `f` in one file, both edited.
        let old = "def f():\n    return 1\n\ndef f():\n    return 2\n";
        let new = old
            .replace("return 1", "return 10")
            .replace("return 2", "return 20");
        let got = Case::new(PY, &["m.py"], Some(old), Some(&new)).run();
        assert_eq!(got.nodes.len(), 2, "{:?}", got.nodes);
        let want: Vec<String> = (0..2)
            .map(|n| symbol_id(PY, SpanSide::New, b"m.py", SymKind::Function, b"f", n))
            .collect();
        let mut ids: Vec<&String> = got.nodes.iter().map(|n| &n.id).collect();
        ids.sort();
        let mut want_sorted: Vec<&String> = want.iter().collect();
        want_sorted.sort();
        assert_eq!(ids, want_sorted);
        // The second definition is ordinal 1, and starts on line 3.
        let second = got
            .nodes
            .iter()
            .find(|n| n.symbol.as_ref().is_some_and(|s| s.start == 3))
            .expect("the second f");
        assert_eq!(second.id, want[1]);
        // One of two same-named definitions changing: its ordinal is still its
        // place among both.
        let new = old.replace("return 2", "return 20");
        let got = Case::new(PY, &["m.py"], Some(old), Some(&new)).run();
        assert_eq!(got.nodes.len(), 1);
        assert_eq!(got.nodes[0].id, want[1]);
    }

    #[test]
    fn an_id_has_no_line_in_it() {
        let text =
            |pad: usize, v: u8| format!("{}fn target() {{\n    {v};\n}}\n", "// pad\n".repeat(pad));
        let at = |pad: usize| {
            let got = rs(&text(pad, 1), &text(pad, 2));
            assert_eq!(got.nodes.len(), 1, "{pad}");
            let n = got.nodes[0].clone();
            let start = n.symbol.as_ref().expect("symbol").start;
            (n.id, start)
        };
        let (id0, start0) = at(0);
        let (id100, start100) = at(100);
        assert_eq!(id0, id100, "a shift of 100 lines changes no id");
        assert_eq!((start0, start100), (0, 100));
    }

    // ---- the tables ----

    #[test]
    fn provenance_allowed_covers_defines_and_uses() {
        use EdgeKind::*;
        use Provenance::*;
        // R77 and R69, written out by hand: all six kinds, all three provenances.
        let table = [
            (MovedFrom, [true, false, false]),
            (SameEditAs, [true, false, false]),
            (DeviatesFrom, [true, true, false]),
            (Governs, [true, false, false]),
            (Defines, [true, true, false]),
            (Uses, [false, true, true]),
        ];
        for (kind, allowed) in table {
            for (p, want) in [Deterministic, Approximate, Inferred]
                .into_iter()
                .zip(allowed)
            {
                assert_eq!(provenance_allowed(kind, p), want, "{kind:?} {p:?}");
                let scope = (kind == Governs).then_some(Scope::Directory);
                let built = Edge::new(kind, "a".into(), "b".into(), p, Vec::new(), 0, scope);
                assert_eq!(built.is_some(), want, "{kind:?} {p:?}: Edge::new");
            }
        }
        assert_eq!(
            [Defines.rank(), Uses.rank()],
            [4, 5],
            "the ranks of the new kinds"
        );
        assert!(NodeKind::Doc < NodeKind::ChangedSymbol);
        assert!(NodeKind::ChangedSymbol < NodeKind::AffectedSymbol);
    }

    #[test]
    fn test_id_is_a_framed_hash() {
        // The expected ids were computed outside this code, with python3
        // hashlib over le64(len) + part for each of the domain `tst1`, the kind
        // byte (0 or 1) and the path bytes.
        let file = test_id(TestKind::File, b"tests/a.rs");
        let infile = test_id(TestKind::InFile, b"src/a.rs");
        assert_eq!(
            file,
            "f62c6b65b8ed35e2809af9c1cd69312621431efba813867448c3280e0d3f3ebc"
        );
        assert_eq!(
            infile,
            "e8254a5d908b8e4fec0051d205597600a9ef53d9b0b21262eaaafb4d0f06414e"
        );
        // The two kinds differ for one path, and the kind is in the hash.
        let path = b"tests/a.rs";
        assert_eq!(
            test_id(TestKind::InFile, path),
            "f54478a2d344b2c684654ccfb23fe753b833ad3874fedcd5c30ad877181de190"
        );
        assert_ne!(
            test_id(TestKind::File, path),
            test_id(TestKind::InFile, path)
        );
        // Lowercase hex of 32 bytes.
        for id in [&file, &infile] {
            assert_eq!(id.len(), 64);
            assert!(id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        }
        // Framed: one hash over the same bytes with no lengths is another id,
        // and so is the hash of a path that holds the kind byte.
        let mut flat = Sha256::new();
        flat.update(b"tst1\x00ab");
        let flat: String = flat.finalize().iter().map(|b| format!("{b:02x}")).collect();
        assert_ne!(test_id(TestKind::File, b"ab"), flat);
        assert_ne!(
            test_id(TestKind::File, b"\x01ab"),
            test_id(TestKind::InFile, b"ab")
        );
        // A split of one byte string between two paths gives two ids, and the
        // domain separates a test id from a doc id of the same path.
        assert_ne!(
            test_id(TestKind::File, b"a/b"),
            test_id(TestKind::File, b"a")
        );
        assert_ne!(test_id(TestKind::File, path), doc_id(path));
        // No offset or clock: the same input is the same id.
        assert_eq!(test_id(TestKind::File, path), file);
    }

    #[test]
    fn provenance_allowed_covers_likely_covers() {
        use EdgeKind::*;
        use Provenance::*;
        // R82 and R69, written out by hand: all seven kinds, all three
        // provenances, as `[deterministic, approximate, inferred]`.
        let table = [
            (MovedFrom, [true, false, false]),
            (SameEditAs, [true, false, false]),
            (DeviatesFrom, [true, true, false]),
            (Governs, [true, false, false]),
            (Defines, [true, true, false]),
            (Uses, [false, true, true]),
            (LikelyCovers, [false, true, true]),
        ];
        assert_eq!(table.len(), 7);
        for (kind, allowed) in table {
            for (p, want) in [Deterministic, Approximate, Inferred]
                .into_iter()
                .zip(allowed)
            {
                assert_eq!(provenance_allowed(kind, p), want, "{kind:?} {p:?}");
                let scope = (kind == Governs).then_some(Scope::Directory);
                let built = Edge::new(kind, "a".into(), "b".into(), p, Vec::new(), 0, scope);
                assert_eq!(built.is_some(), want, "{kind:?} {p:?}: Edge::new");
            }
        }
        // The rank sorts it last, and a test node after every other node.
        assert_eq!(LikelyCovers.rank(), 6);
        assert!(Uses < LikelyCovers);
        assert!(NodeKind::AffectedSymbol < NodeKind::Test);
        assert_eq!(
            serde_json::to_string(&LikelyCovers).expect("json"),
            "\"likely_covers\""
        );
    }

    #[test]
    fn a_test_node_json_has_the_r82_fields() {
        // The fields of a doc node, and nothing else: kind, id, path,
        // path_bytes_hex and state.
        for (kind, state, text) in [
            (TestKind::File, DocState::Unchanged, "unchanged"),
            (TestKind::File, DocState::Modified, "modified"),
            (TestKind::InFile, DocState::Added, "added"),
        ] {
            let path = b"tests/a.rs";
            let n = Node {
                kind: NodeKind::Test,
                id: test_id(kind, path),
                path: "tests/a.rs".into(),
                path_bytes_hex: hex(path),
                state,
                symbol: None,
                clause: None,
            };
            assert_eq!(
                serde_json::to_string(&n).expect("json"),
                format!(
                    r#"{{"kind":"test","id":"{}","path":"tests/a.rs","path_bytes_hex":"74657374732f612e7273","state":"{text}"}}"#,
                    n.id
                )
            );
        }
    }

    #[test]
    fn a_doc_node_json_is_unchanged() {
        let n = Node {
            kind: NodeKind::Doc,
            id: "aa".into(),
            path: "AGENTS.md".into(),
            path_bytes_hex: "4147454e54532e6d64".into(),
            state: DocState::Modified,
            symbol: None,
            clause: None,
        };
        assert_eq!(
            serde_json::to_string(&n).expect("json"),
            r#"{"kind":"doc","id":"aa","path":"AGENTS.md","path_bytes_hex":"4147454e54532e6d64","state":"modified"}"#
        );
    }

    #[test]
    fn a_symbol_node_json_has_the_r77_fields() {
        let n = Node {
            kind: NodeKind::ChangedSymbol,
            id: "bb".into(),
            path: "src/lib.rs".into(),
            path_bytes_hex: hex(b"src/lib.rs"),
            state: DocState::Removed,
            symbol: Some(SymbolFields {
                name: "alpha".into(),
                name_bytes_hex: hex(b"alpha"),
                symbol_kind: SymKind::Module,
                lang: RS,
                side: SpanSide::Old,
                start: 7,
                len: 3,
            }),
            clause: None,
        };
        assert_eq!(
            serde_json::to_string(&n).expect("json"),
            concat!(
                r#"{"kind":"changed_symbol","id":"bb","path":"src/lib.rs","#,
                r#""path_bytes_hex":"7372632f6c69622e7273","state":"removed","#,
                r#""name":"alpha","name_bytes_hex":"616c706861","symbol_kind":"module","#,
                r#""lang":"rust","side":"old","start":7,"len":3}"#
            )
        );
        // The names of the closed sets.
        let kinds = [
            (SymKind::Function, "function"),
            (SymKind::Struct, "struct"),
            (SymKind::Enum, "enum"),
            (SymKind::Union, "union"),
            (SymKind::Trait, "trait"),
            (SymKind::Type, "type"),
            (SymKind::Const, "const"),
            (SymKind::Static, "static"),
            (SymKind::Macro, "macro"),
            (SymKind::Module, "module"),
            (SymKind::Class, "class"),
        ];
        for (k, text) in kinds {
            assert_eq!(
                serde_json::to_string(&k).expect("json"),
                format!("\"{text}\"")
            );
        }
        for (s, text) in [
            (DocState::Added, "added"),
            (DocState::Removed, "removed"),
            (DocState::Unchanged, "unchanged"),
            (DocState::Modified, "modified"),
        ] {
            assert_eq!(
                serde_json::to_string(&s).expect("json"),
                format!("\"{text}\"")
            );
        }
        assert_eq!(
            serde_json::to_string(&NodeKind::AffectedSymbol).expect("json"),
            "\"affected_symbol\""
        );
    }

    // ---- defines_edges ----

    const FN_OLD: &str = "fn alpha() {\n    one();\n}\n\nfn beta() {\n    two();\n}\n";

    #[test]
    fn a_changed_function_is_a_node_and_one_defines_edge() {
        let new = FN_OLD.replace("one()", "uno()");
        let got = rs(FN_OLD, &new);
        assert_eq!((got.nodes.len(), got.edges.len()), (1, 1), "{got:?}");
        assert!(got.incomplete.is_empty());
        let n = &got.nodes[0];
        let id = symbol_id(
            RS,
            SpanSide::New,
            b"src/lib.rs",
            SymKind::Function,
            b"alpha",
            0,
        );
        let s = n.symbol.as_ref().expect("symbol fields");
        assert_eq!(
            (n.kind, n.id.as_str(), n.path.as_str(), n.state),
            (
                NodeKind::ChangedSymbol,
                id.as_str(),
                "src/lib.rs",
                DocState::Modified
            )
        );
        assert_eq!(n.path_bytes_hex, hex(b"src/lib.rs"));
        assert_eq!(
            (
                s.name.as_str(),
                s.symbol_kind,
                s.lang,
                s.side,
                s.start,
                s.len
            ),
            ("alpha", SymKind::Function, RS, SpanSide::New, 0, 3)
        );
        assert_eq!(s.name_bytes_hex, hex(b"alpha"));
        let e = &got.edges[0];
        assert_eq!(
            (
                e.kind,
                e.from.as_str(),
                e.to.as_str(),
                e.provenance,
                e.evidence_total,
                e.scope
            ),
            (
                EdgeKind::Defines,
                "hunk-0-0",
                id.as_str(),
                Provenance::Deterministic,
                1,
                None
            )
        );
        // The evidence is the hunk's own span, from the shared function.
        let h = Case::new(RS, &["src/lib.rs"], Some(FN_OLD), Some(&new));
        let want = hunk_span(&h.hunks[0], &h.files);
        assert_eq!(e.evidence, vec![want]);
        assert_eq!((want.side, want.start, want.len), (SpanSide::New, 1, 1));
    }

    #[test]
    fn overlap_is_deterministic_and_header_and_decoration_are_approximate() {
        // Overlap: a body edit.
        let new = FN_OLD.replace("two()", "deux()");
        let got = rs(FN_OLD, &new);
        assert_eq!(got.edges[0].provenance, Provenance::Deterministic);
        // Decoration: a doc comment directly before a function.
        let old = "fn a() {}\n\n// about b\nfn b() {}\n";
        let new = old.replace("// about b", "// about b, now longer");
        let got = rs(old, &new);
        assert_eq!(got.nodes.len(), 1, "{got:?}");
        assert_eq!(got.nodes[0].symbol.as_ref().expect("symbol").name, "b");
        assert_eq!(got.edges[0].provenance, Provenance::Approximate);
        // Header: a touch of the first line of an enclosing module and a function
        // inside it.
        let old = "mod m {\n    fn f() {\n        x();\n    }\n}\n";
        let new = old
            .replace("mod m", "pub mod m")
            .replace("fn f()", "pub fn f()");
        let got = rs(old, &new);
        let by_name = |name: &str| {
            let n = got
                .nodes
                .iter()
                .find(|n| n.symbol.as_ref().is_some_and(|s| s.name == name))
                .unwrap_or_else(|| panic!("no node {name}"));
            got.edges.iter().find(|e| e.to == n.id).expect("its edge")
        };
        assert_eq!(by_name("m").provenance, Provenance::Approximate);
        assert_eq!(by_name("f").provenance, Provenance::Deterministic);
    }

    #[test]
    fn there_is_one_edge_for_each_hunk_and_symbol() {
        // Two hunks in one function: one node, two edges.
        let old = "fn big() {\n    a();\n    b();\n    c();\n    d();\n}\n";
        let new = old.replace("a()", "aa()").replace("d()", "dd()");
        let got = rs(old, &new);
        assert_eq!((got.nodes.len(), got.edges.len()), (1, 2), "{got:?}");
        assert!(got.edges.iter().all(|e| e.to == got.nodes[0].id));
        assert_ne!(got.edges[0].from, got.edges[1].from);
        // One hunk across two functions: two nodes, two edges.
        let old = "fn p() {\n    a();\n}\nfn q() {\n    b();\n}\n";
        let new = old.replace("}\nfn q() {", "} // end\nfn q() { // start");
        let got = rs(old, &new);
        assert_eq!((got.nodes.len(), got.edges.len()), (2, 2), "{got:?}");
        assert_eq!(got.edges[0].from, got.edges[1].from);
        assert_ne!(got.edges[0].to, got.edges[1].to);
    }

    #[test]
    fn a_removed_symbol_is_a_node_on_the_old_side() {
        let old = "fn keep() {}\nfn gone() {\n    1;\n}\n";
        let new = "fn keep() {}\n";
        let got = rs(old, new);
        assert_eq!((got.nodes.len(), got.edges.len()), (1, 1), "{got:?}");
        let n = &got.nodes[0];
        let s = n.symbol.as_ref().expect("symbol");
        assert_eq!(n.state, DocState::Removed);
        assert_eq!(
            (s.name.as_str(), s.side, s.start, s.len),
            ("gone", SpanSide::Old, 1, 3)
        );
        assert_eq!(
            n.id,
            symbol_id(
                RS,
                SpanSide::Old,
                b"src/lib.rs",
                SymKind::Function,
                b"gone",
                0
            )
        );
        // The hunk only removes lines, so its span is on the old side too.
        assert_eq!(got.edges[0].evidence[0].side, SpanSide::Old);
    }

    #[test]
    fn an_added_function_has_the_state_added() {
        let new = format!("{FN_OLD}\nfn gamma() {{}}\n");
        let got = rs(FN_OLD, &new);
        assert_eq!(got.nodes.len(), 1, "{got:?}");
        assert_eq!(got.nodes[0].state, DocState::Added);
    }

    #[test]
    fn a_deleted_file_lists_its_symbols_on_the_old_side_with_the_old_path() {
        let got = Case::new(RS, &["old/gone.rs"], Some(FN_OLD), None).run();
        assert_eq!(got.nodes.len(), 2, "{got:?}");
        for n in &got.nodes {
            let s = n.symbol.as_ref().expect("symbol");
            assert_eq!(
                (n.state, s.side, n.path.as_str()),
                (DocState::Removed, SpanSide::Old, "old/gone.rs")
            );
        }
        assert_eq!(got.edges.len(), 2);
    }

    #[test]
    fn two_paths_with_an_identical_blob_pair_give_two_nodes_and_two_edge_sets() {
        let new = FN_OLD.replace("one()", "uno()");
        let case = Case::new(RS, &["a/lib.rs", "b/lib.rs"], Some(FN_OLD), Some(&new));
        // The pair is shared: one `Changes`.
        assert!(Rc::ptr_eq(
            &case.changed[0].changes,
            &case.changed[1].changes
        ));
        let got = case.run();
        assert_eq!((got.nodes.len(), got.edges.len()), (2, 2), "{got:?}");
        let paths: Vec<&str> = got.nodes.iter().map(|n| n.path.as_str()).collect();
        assert_eq!(paths.len(), 2);
        assert!(paths.contains(&"a/lib.rs") && paths.contains(&"b/lib.rs"));
        assert_ne!(got.nodes[0].id, got.nodes[1].id);
        let froms: BTreeSet<&str> = got.edges.iter().map(|e| e.from.as_str()).collect();
        assert_eq!(froms, BTreeSet::from(["hunk-0-0", "hunk-1-0"]));
        // Each edge ends at the node of its own path.
        for e in &got.edges {
            let n = got.nodes.iter().find(|n| n.id == e.to).expect("node");
            let want = if e.from == "hunk-0-0" {
                "a/lib.rs"
            } else {
                "b/lib.rs"
            };
            assert_eq!(n.path, want);
        }
    }

    #[test]
    fn the_node_cap_counts_every_path_and_sets_symbols_nodes() {
        let old = "fn a() {\n    1;\n}\nfn b() {\n    1;\n}\nfn c() {\n    1;\n}\n";
        let new = old.replace("1;", "2;");
        let case = Case::new(RS, &["x.rs", "y.rs"], Some(old), Some(&new));
        // 6 symbols over two paths, a cap of 4: the first path's 3, then 1.
        let _caps = Caps::set(4, MAX_SYMBOL_EDGES);
        let got = case.run();
        assert_eq!(got.nodes.len(), 4, "{:?}", got.nodes);
        assert_eq!(got.incomplete, ["symbols_nodes"]);
        let on_y = got.nodes.iter().filter(|n| n.path == "y.rs").count();
        assert_eq!(on_y, 1, "file order, then definition order");
        // A cap that fits exactly says nothing.
        let _caps = Caps::set(6, MAX_SYMBOL_EDGES);
        let got = case.run();
        assert_eq!(got.nodes.len(), 6);
        assert!(got.incomplete.is_empty());
        // No edge ends at a symbol that has no node.
        let ids: BTreeSet<&str> = got.nodes.iter().map(|n| n.id.as_str()).collect();
        assert!(got.edges.iter().all(|e| ids.contains(e.to.as_str())));
    }

    #[test]
    fn the_edge_cap_sets_symbols_links_and_leaves_no_node_without_an_edge() {
        let old = "fn a() {\n    1;\n}\nfn b() {\n    1;\n}\nfn c() {\n    1;\n}\n";
        let new = old.replace("1;", "2;");
        let case = Case::new(RS, &["x.rs"], Some(old), Some(&new));
        let _caps = Caps::set(MAX_SYMBOL_NODES, 2);
        let got = case.run();
        assert_eq!((got.nodes.len(), got.edges.len()), (2, 2), "{got:?}");
        assert_eq!(got.incomplete, ["symbols_links"]);
        let ids: BTreeSet<&str> = got.edges.iter().map(|e| e.to.as_str()).collect();
        assert!(got.nodes.iter().all(|n| ids.contains(n.id.as_str())));
    }

    #[test]
    fn the_edge_cap_cuts_the_hunks_of_one_symbol() {
        // One function, three hunks, a cap of two edges: two edges and the node.
        let old = "fn big() {\n    a();\n    b();\n    c();\n    d();\n    e();\n}\n";
        let new = old
            .replace("a()", "aa()")
            .replace("c()", "cc()")
            .replace("e()", "ee()");
        let case = Case::new(RS, &["x.rs"], Some(old), Some(&new));
        assert_eq!(case.run().edges.len(), 3, "the control");
        let _caps = Caps::set(MAX_SYMBOL_NODES, 2);
        let got = case.run();
        assert_eq!((got.nodes.len(), got.edges.len()), (1, 2), "{got:?}");
        assert_eq!(got.incomplete, ["symbols_links"]);
    }

    #[test]
    fn a_renamed_file_names_the_old_path_for_a_removed_symbol_and_the_new_for_an_added_one() {
        let old = "fn alpha() {\n    1;\n}\n";
        let new = "fn omega() {\n    1;\n}\n";
        let case = Case::new(RS, &["x.rs"], Some(old), Some(new));
        let paths: Vec<FilePaths> = vec![(Some(&b"old/a.rs"[..]), Some(&b"new/a.rs"[..]))];
        let got = defines_edges(&case.changed, &case.hunks, &case.files, &paths);
        assert_eq!(got.nodes.len(), 2, "{got:?}");
        let find = |name: &str| {
            got.nodes
                .iter()
                .find(|n| n.symbol.as_ref().is_some_and(|s| s.name == name))
                .expect("node")
        };
        let (gone, added) = (find("alpha"), find("omega"));
        assert_eq!(
            (gone.state, gone.path.as_str()),
            (DocState::Removed, "old/a.rs")
        );
        assert_eq!(
            (added.state, added.path.as_str()),
            (DocState::Added, "new/a.rs")
        );
        assert_eq!(
            gone.id,
            symbol_id(
                RS,
                SpanSide::Old,
                b"old/a.rs",
                SymKind::Function,
                b"alpha",
                0
            )
        );
        assert_eq!(
            added.id,
            symbol_id(
                RS,
                SpanSide::New,
                b"new/a.rs",
                SymKind::Function,
                b"omega",
                0
            )
        );
    }

    #[test]
    fn a_cut_in_the_links_and_a_skipped_name_set_their_codes() {
        let one = |cut: bool, names_skipped: bool| {
            let mut case = Case::new(RS, &["x.rs"], Some(FN_OLD), Some(FN_OLD));
            case.changed[0].changes = Rc::new(Changes {
                changed: Vec::new(),
                cut,
                names_skipped,
            });
            case.run().incomplete
        };
        assert!(one(false, false).is_empty());
        assert_eq!(one(true, false), ["symbols_links"]);
        assert_eq!(one(false, true), ["symbols_names"]);
        assert_eq!(one(true, true), ["symbols_links", "symbols_names"]);
    }

    #[test]
    fn a_name_with_a_control_or_bidi_mark_is_escaped_with_its_exact_bytes() {
        // A hostile model: no parser gives such an identifier, but the stage
        // reads the name from the bytes a `Def` points at.
        let src: &[u8] = b"fn a\x1b\xe2\x80\xaeb\xff() {}\n";
        let name = 3..src.len() - 6;
        let name_bytes = src.get(name.clone()).expect("name").to_vec();
        assert_eq!(name_bytes, b"a\x1b\xe2\x80\xaeb\xff");
        let def = Def {
            kind: SymKind::Function,
            name: u32::try_from(name.start).unwrap()..u32::try_from(name.end).unwrap(),
            start_byte: 0,
            end_byte: u32::try_from(src.len()).unwrap(),
            first_row: 0,
            last_row: 0,
            header_rows: 1,
        };
        let syms = Rc::new(Symbols {
            defs: vec![def],
            idents: Vec::new(),
            names_skipped: false,
            test_ranges: Vec::new(),
            test_ranges_cut: false,
        });
        let mut case = Case::new(
            RS,
            &["p/x.rs"],
            Some("fn a() {}\n"),
            Some("fn a() { 1; }\n"),
        );
        case.changed[0].new_symbols = Some(Rc::clone(&syms));
        case.changed[0].new_src = Rc::new(src.to_vec());
        case.changed[0].changes = Rc::new(Changes {
            changed: vec![Changed {
                def: 0,
                side: Side::Added,
                state: SymState::Modified,
                hunks: vec![(0, Via::Overlap)],
            }],
            cut: false,
            names_skipped: false,
        });
        let got = case.run();
        assert_eq!(got.nodes.len(), 1, "{got:?}");
        let s = got.nodes[0].symbol.as_ref().expect("symbol");
        assert_eq!(s.name, crate::escape_text(&name_bytes));
        assert!(
            !s.name.contains('\x1b') && !s.name.contains('\u{202e}'),
            "{:?}",
            s.name
        );
        assert_eq!(s.name_bytes_hex, hex(&name_bytes));
        assert_eq!(
            got.nodes[0].id,
            symbol_id(
                RS,
                SpanSide::New,
                b"p/x.rs",
                SymKind::Function,
                &name_bytes,
                0
            )
        );
    }

    #[test]
    fn a_path_with_a_control_character_or_non_utf8_bytes_is_escaped_with_hex() {
        let new = FN_OLD.replace("one()", "uno()");
        let mut case = Case::new(RS, &["x.rs"], Some(FN_OLD), Some(&new));
        let path: &[u8] = b"d\xff\x1b/\xe2\x80\xae.rs";
        case.paths = vec![path.to_vec()];
        let got = case.run();
        let n = &got.nodes[0];
        assert_eq!(n.path, crate::escape_text(path));
        assert!(!n.path.contains('\x1b'));
        assert_eq!(n.path_bytes_hex, hex(path));
        assert_eq!(
            n.id,
            symbol_id(RS, SpanSide::New, path, SymKind::Function, b"alpha", 0)
        );
    }

    #[test]
    fn a_hostile_changes_list_makes_no_node_and_no_panic() {
        // A def index, a hunk index and a name range that point nowhere.
        let mut case = Case::new(RS, &["x.rs"], Some(FN_OLD), Some(FN_OLD));
        let bad = |def: u32, hunk: u32| Changed {
            def,
            side: Side::Added,
            state: SymState::Modified,
            hunks: vec![(hunk, Via::Overlap)],
        };
        case.changed[0].changes = Rc::new(Changes {
            changed: vec![bad(99, 0), bad(0, 99)],
            cut: false,
            names_skipped: false,
        });
        let got = case.run();
        assert!(got.nodes.is_empty() && got.edges.is_empty(), "{got:?}");
    }
}
