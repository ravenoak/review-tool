//! The clause stage (M3.1, Task 50; M3.2, Task 53): `clause` nodes, `in_clause`
//! edges and `clause_matches` edges for the changed governance Markdown files of
//! a model.
//!
//! * **Which files.** A file is read only if its content kind is `governance`
//!   (ADR 0021: the built-in list and the `[[governs]]` docs of the rules
//!   commit, never of head, I4) and its display path ends in `.md` or `.markdown`,
//!   case folded (`is_markdown_path`). The display path is the new path, or the
//!   old path for a deleted file, and it is the gate for both sides: a file
//!   renamed from `a.txt` to `a.md` has clause nodes on both sides (the base side
//!   at `a.txt`), and one renamed from `a.md` to `a.txt` has none, only its plain
//!   hunks. The verifier tests the display path of the file of the span, not the
//!   path of the node. The builder picks them while it walks the
//!   files, with line hunks and UTF-8 text. A file with another note, such as
//!   `non_utf8`, is not read. Each side that exists is read from the bytes the
//!   line diff already read: the base side for a deleted, modified or renamed
//!   file, the head side for an added, modified or renamed one. A deleted file
//!   has one hunk over all its lines, so all its clauses are `removed`. An added
//!   file's clauses are all `added`.
//! * **The budget.** `claim_parse_budget` charges the length of each side to
//!   `max_total_parse_bytes` in file order, in the file loop of the builder,
//!   before tree-sitter or this stage reads the next file (R56). The counter and
//!   the spent flag are the ones tree-sitter uses, so a file of either kind that
//!   comes after a spent budget is `parse_budget_exceeded`. A Markdown side is
//!   charged its length and nothing more: the parser serves no extra bytes, and
//!   its own bounds (side cap, cancel, node budget) are counters. Every path is
//!   charged, even one that holds a pair of blobs seen before: a copy parses
//!   again, and the budget bounds the copies. That is stricter than the
//!   once-for-each-pair rule of tree-sitter (R56).
//! * **Per side.** `parse_markdown`, then `clauses_of`. Both sides are read
//!   before any node is made, so a file with a side that trips has no node on
//!   the other side either, only its reason (I6): `parse_budget_exceeded` for a
//!   Markdown stop (`SideTooLarge`, `Cancelled`, `NodeBudget`),
//!   `clause_budget_exceeded` for `ClauseStop::Budget`. The file keeps its plain
//!   hunks.
//! * **Which clauses are nodes** (M3.2 amends M3.1). A clause is a node if its
//!   lines meet the changed lines of its side of some hunk of the file (the old
//!   range for the base text, the new range for the head text), or if it is an
//!   end of a `clause_matches` edge. A range that is empty meets nothing (an
//!   insertion has no old lines, a deletion no new ones), so a clause next to an
//!   insertion is not a node. Lines meet when `start < other_start + other_len`
//!   on both sides. A clause that meets no hunk and has no edge has no node, and
//!   a pair of clauses that no hunk meets has neither node nor edge: an unchanged
//!   clause never has an edge. A partner that meets no hunk is a node with its
//!   match edge only.
//! * **Matches** (M3.2). Both sides of a file are matched by `match_clauses`, under
//!   a counter for the pair that is charged to the counter of the model
//!   (`Work`). A pair is a *unit* when a hunk meets one of its clauses at least:
//!   two nodes, their `in_clause` edges and one `clause_matches` edge from the
//!   head clause to the base clause, with the base span first. The state of both
//!   ends is `modified`. An unpaired clause that meets a hunk is `removed` on the
//!   base side and `added` on the head side. No state says `unchanged` or
//!   `moved`: `relation` and `text_equal` on the edge say it (P3).
//! * **Across files** (M3.2). After the files, a clause left `removed` and one
//!   left `added` with the same kind and text digest, unique on both sides over
//!   the whole model and in two files, are paired with `block_exact`, `moved` and
//!   a score of 1000 (`cross_pairs`). Only clauses that have a node take part, so
//!   a clause that no hunk meets is never paired. A stage that stopped at a cap
//!   pairs nothing more.
//! * **Work.** A matcher that passes its limit gives the file
//!   `clause_budget_exceeded`, no node on either side and its plain hunks (I6),
//!   as a Markdown stop does. The counter of the model passes its limit once, and
//!   then every later file (a file with one side too) has the reason: a counter
//!   that has tripped stays tripped.
//! * **Lines.** The lines of a clause are those of the line diff: a line ends at
//!   `\n` only (`linediff::lines`). `clauses_of` counts a lone `\r` as a line end
//!   too, as comrak does, so for a side that holds a lone `\r` the lines are
//!   placed again from the byte range of the clause. Otherwise the lines of
//!   `Clause::lines` are used. A clause on such a side is then placed by what the
//!   diff calls a line, and meets the hunk the diff made.
//! * **Edges.** One `in_clause` edge from the id of each hunk the clause meets
//!   (a clause that spans two hunks has two edges), `deterministic`, with one
//!   evidence span equal to the span of the node. A unit is made with all its
//!   nodes and edges or not at all. The `clause_matches` edge is `deterministic`
//!   when the normalized texts are equal (score 1000) and `approximate` when
//!   they are not (`Edge::new_match`), with one old span and one new span.
//! * **Wording** (M3.3). A heading, paragraph or table-row clause that becomes a
//!   node is read once (`wording::scan`) and gets `wording` when it has a modal
//!   word or a class (`unit_wording`). The modal words of a node are its own, in
//!   byte order, at most `MAX_MODALS` (`modals_cut` says more were found; the
//!   classes read all of them). A clause with no partner is `added` (head) or
//!   `removed` (base). A matched pair is judged by `judge_pair` on both texts,
//!   and its classes, rules, confidence and signals go on the head node: the
//!   base node of the pair keeps its modals. A pair of equal digests has no
//!   class. A node paired later by the exact pass across files (equal digests)
//!   loses the class it was made with and keeps its modals. Other block kinds
//!   have no wording. The scan is counted (`WORDING_STEPS` in tests) and is
//!   linear in the text of the nodes.
//! * **Heading text.** `heading_path` is the escaped text of each enclosing
//!   heading, and `heading_path_hex` is the lowercase hex of the source bytes
//!   that text was made from: the heading text cut to at most 256 bytes and its
//!   escaped text to at most 1 KiB, each on a character boundary (the escape of
//!   a character is never split). So `heading_path[i]` is `escape_text` of the
//!   bytes `heading_path_hex[i]` names. A heading that was cut says so:
//!   `heading_cut` is `true` when any entry was cut and is left out otherwise
//!   (P6: the text shown is never passed off as the whole). The id and the digest
//!   use the whole text. Every node repeats its headings, so the output is
//!   bounded twice: by the two cuts, and by the byte budget below.
//! * **Caps.** At most `MAX_CLAUSE_NODES` nodes and `MAX_CLAUSE_EDGES` edges
//!   (`in_clause` and `clause_matches` together) in a model, and `MAX_CLAUSE_BYTES` (8 MiB) of JSON for the fields of a node that
//!   grow with its file, its headings and its nesting, summed over all the nodes:
//!   `path`, `path_bytes_hex`, `heading_path`, `heading_path_hex` and
//!   `containers`, and from M3.3 `wording` (`node_bytes`; a backslash and a quote
//!   count two, a name in `containers` counts its length, its quotes and a comma,
//!   and a wording counts `wording_bytes`: 64 and 160 for each modal and signal,
//!   an estimate). At the first
//!   unit that would pass one
//!   the stage stops, reads no more files and says `clause_nodes`, `clause_edges`
//!   or `clause_bytes` in `graph.incomplete`. A file the stage did not reach has
//!   no reason of its own. Without the byte budget, 20,000 clauses under six
//!   full headings (about 10 KiB of JSON each) would write 200 MiB, and 20,000
//!   clauses of a file with a path of 4,096 bytes (12 KiB each) 240 MiB, and a
//!   clause 262,000 quotes deep lists 262,000 names (3.6 MB). The other fields
//!   of a node are of a fixed size, under 1 KiB for each node, so the JSON of
//!   all the nodes is at most the budget plus 1 KiB for each node, and the
//!   wording of a node is at most 64 + 160 * 32 bytes. The cost of a
//!   node is read before the node is made (`stage_cost`): the path and the
//!   headings of the side and the clause, the names of the containers from the
//!   JSON bytes kept on the chain of the clause, in O(1), and its wording, which
//!   the stage reads first. The names are copied
//!   (`MdDoc::containers`) only for a node that is made, so a clause that the
//!   budget refuses copies nothing, and no clause costs work in its depth until it
//!   is a node. The arena of containers is kept with the side (`SideRead::doc`).
//!   `node_bytes` of the node made, which the verifier counts, is the cost the
//!   stage charged, and a test says so.
//! * **Work.** For a side with a lone `\r` the lines of the diff are found from
//!   the offsets of its newlines, built once for the side, and a clause is placed
//!   by two binary searches: the work is linear in the text and the number of
//!   clauses. A scan from the file start for each clause was quadratic.
//! * **Order.** Files in file order, the base side before the head side, clauses
//!   in document order. `graph::finish` sorts the nodes by (kind, id) and the
//!   edges by (kind rank, from, to). Nothing here reads a map in order.

use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use super::clause_match::{
    MAX_MODEL_WORK, MatchStop, Matching, Relation, SideInput, Via, Work, match_clauses,
};
use super::clauses::{Clause, ClauseStop, Clauses, clause_id, clauses_of};
use super::governs::FilePaths;
use super::graph::{
    ClauseFields, ClauseMatch, ClauseRelation, ClauseVia, DocState, Edge, EdgeKind, Modal, Node,
    NodeKind, Provenance, Span, SpanSide, Wording, WordingClass, WordingRule, WordingSignal, hex,
};
use super::lexicon::ENTRIES;
use super::markdown::{
    BlockKind, Container, MAX_MARKDOWN_SIDE_BYTES, MdDoc, MdStop, parse_markdown,
};
use super::wording::{Class, Judgement, Rule, Scan, Side, judge_alone, judge_pair, scan};
use super::{ModelHunk, Reason};
use crate::escape_text;

/// "No pair", in the table of pairs of a side.
const NO_PAIR: usize = usize::MAX;

/// The most `clause` nodes in a model. Past it no more are made and
/// `graph.incomplete` says `clause_nodes`.
pub(crate) const MAX_CLAUSE_NODES: usize = 20_000;

/// The most `in_clause` edges in a model. Past it no more are made and
/// `graph.incomplete` says `clause_edges`.
pub(crate) const MAX_CLAUSE_EDGES: usize = 50_000;

/// The most bytes, in JSON, that the repeated strings of all the clause nodes of
/// a model may hold (8 MiB): `path`, `path_bytes_hex`, `heading_path` and
/// `heading_path_hex`, which each node copies from its file and its headings,
/// and `containers`, one name for each level of nesting around the clause.
/// Without this a 512 KiB file could write hundreds of MiB. Past it no more
/// nodes are made and `graph.incomplete` says `clause_bytes`. The name keeps
/// `clause_bytes` for the fields it counts, not only the headings.
pub(crate) const MAX_CLAUSE_BYTES: usize = 8 * 1024 * 1024;

/// The most modal words a node lists. A node that has more says so
/// (`modals_cut`); its classes are read from all of them.
pub(crate) const MAX_MODALS: usize = 16;

#[cfg(test)]
thread_local! {
    /// The caps a test runs the stage with, on this thread, in place of
    /// `MAX_CLAUSE_NODES`, `MAX_CLAUSE_EDGES` and `MAX_CLAUSE_BYTES`: a test
    /// cannot afford the real ones for every case.
    pub(crate) static CLAUSE_NODES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_CLAUSE_NODES) };
    pub(crate) static CLAUSE_EDGES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_CLAUSE_EDGES) };
    pub(crate) static CLAUSE_BYTES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_CLAUSE_BYTES) };
    /// The steps the stage took to place clauses on the lines of the diff, on
    /// this thread: one for each byte it read and each probe of a search. A test
    /// reads it to see that the work is linear in the text.
    pub(crate) static LINE_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The steps the stage took to read wording (`wording::scan` and
    /// `judge_pair`), on this thread: a test reads it to see that the work is
    /// linear in the text of the nodes.
    pub(crate) static WORDING_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The limit of the matching work of a model, on this thread, in place of
    /// `MAX_MODEL_WORK`: a test cannot afford to spend 256 Mi units.
    pub(crate) static MODEL_WORK: std::cell::Cell<u64> =
        const { std::cell::Cell::new(MAX_MODEL_WORK) };
    /// The units of matching work the last stage of this thread spent.
    pub(crate) static WORK_USED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// A seam for the tests of the refusal of `Edge::new_match`: when set, the
    /// stage breaks the agreement between the score and `text_equal` of each pair
    /// the matcher returns (a matcher that broke its promise), so that no pair
    /// can make an edge.
    pub(crate) static BREAK_PAIRS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The counter of the matching work of one model: `MAX_MODEL_WORK` units, or what
/// a test set.
pub(crate) fn model_work() -> Work {
    #[cfg(test)]
    return Work::new(MODEL_WORK.with(|c| c.get()));
    #[cfg(not(test))]
    Work::new(MAX_MODEL_WORK)
}

/// Count `n` steps of placing clauses on lines.
fn line_steps(n: usize) {
    #[cfg(test)]
    LINE_STEPS.with(|c| c.set(c.get().saturating_add(n as u64)));
    #[cfg(not(test))]
    let _ = n;
}

/// Count `n` steps of reading wording.
fn wording_steps(n: u64) {
    #[cfg(test)]
    WORDING_STEPS.with(|c| c.set(c.get().saturating_add(n)));
    #[cfg(not(test))]
    let _ = n;
}

/// The most bytes of headings in a model, or what a test set.
pub(crate) fn clause_byte_cap() -> usize {
    #[cfg(test)]
    return CLAUSE_BYTES.with(|c| c.get());
    #[cfg(not(test))]
    MAX_CLAUSE_BYTES
}

/// The bytes of `s` in a JSON string: a backslash and a quote take two.
pub(crate) fn json_len(s: &str) -> usize {
    s.len()
        .saturating_add(s.bytes().filter(|&b| b == b'\\' || b == b'"').count())
}

/// What the headings of a node write: `heading_path` and `heading_path_hex`.
pub(crate) fn heading_bytes(f: &ClauseFields) -> usize {
    f.heading_path
        .iter()
        .chain(&f.heading_path_hex)
        .fold(0, |sum, s| sum.saturating_add(json_len(s)))
}

/// The bytes of the JSON string of one container, with its quotes (`Container::
/// json_len`, which a test compares with serde_json for each variant).
pub(crate) fn container_json_len(c: Container) -> usize {
    c.json_len()
}

/// What `containers` writes in JSON bytes: for each entry the length of its
/// name as a JSON string, and a comma. A clause nested N deep lists N names, so
/// this is not short: a 512 KiB side can hold about 512K entries in all.
pub(crate) fn containers_bytes(containers: &[Container]) -> usize {
    containers.iter().fold(0usize, |sum, c| {
        sum.saturating_add(container_json_len(*c).saturating_add(1))
    })
}

/// What the wording of a node writes, in JSON bytes, as the byte budget counts it
/// (M3.3): 64 for the field and 160 for each modal word and each signal, an
/// estimate that the stage and the verifier share. Nothing for a node with no
/// wording.
pub(crate) fn wording_bytes(w: Option<&Wording>) -> usize {
    w.map_or(0, |w| {
        64usize
            .saturating_add(160usize.saturating_mul(w.modals.len().saturating_add(w.signals.len())))
    })
}

/// What a node writes of the values that grow with its file, its headings and
/// its nesting, in JSON bytes, as the byte budget counts it: `path`,
/// `path_bytes_hex`, `heading_path`, `heading_path_hex` and `containers` (one
/// name for each quote or item around the clause, so as many as its depth). The
/// other fields are of a fixed size: ids and digests are 64 bytes, the span and
/// the offsets are numbers.
pub(crate) fn node_bytes(n: &Node) -> usize {
    json_len(&n.path)
        .saturating_add(n.path_bytes_hex.len())
        .saturating_add(n.clause.as_ref().map_or(0, heading_bytes))
        .saturating_add(
            n.clause
                .as_ref()
                .map_or(0, |f| containers_bytes(&f.containers)),
        )
        .saturating_add(wording_bytes(
            n.clause.as_ref().and_then(|f| f.wording.as_ref()),
        ))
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
pub(crate) fn claim_parse_budget(
    lens: [Option<usize>; 2],
    budget: u64,
    used: &mut u64,
    spent: &mut bool,
) -> Option<Reason> {
    for len in lens.into_iter().flatten() {
        if len > MAX_MARKDOWN_SIDE_BYTES {
            return Some(Reason::ParseBudgetExceeded);
        }
        let len = u64::try_from(len).unwrap_or(u64::MAX);
        // A sum that overflows does not fit.
        match used.checked_add(len) {
            Some(total) if !*spent && total <= budget => *used = total,
            _ => {
                *spent = true;
                return Some(Reason::ParseBudgetExceeded);
            }
        }
    }
    None
}

/// What the stage made.
#[derive(Default)]
pub(crate) struct ClauseGraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// `graph.incomplete` codes: `clause_nodes`, `clause_edges`, `clause_bytes`.
    pub incomplete: Vec<&'static str>,
    /// The files that have no clause nodes and why, as (file index, reason).
    pub reasons: Vec<(usize, Reason)>,
}

/// One side of a file, read: its clauses and where its lines are counted.
struct SideRead<'a> {
    side: SpanSide,
    path: &'a [u8],
    /// The text of the side, which the matcher reads.
    text: &'a str,
    /// The blocks and the arena of containers the clauses point into. A clause
    /// has a handle, and a node copies the names of its containers from here
    /// only when it is made.
    doc: MdDoc,
    /// The JSON bytes a node at `path` writes of the path: `path` and
    /// `path_bytes_hex`. The same for every node of the side.
    path_cost: usize,
    clauses: Clauses,
    /// Set when a lone `\r` is in the text, so that `Clause::lines` is not the
    /// lines of the diff: the newlines of the text, to place a clause by them.
    diff_lines: Option<DiffLines>,
    /// The changed lines of this side: (hunk index in the model, first line,
    /// line count) for each hunk that has lines on it, in line order.
    ranges: Vec<(usize, usize, usize)>,
}

/// The reason a side gives a file, or `None` if its bytes are not UTF-8 (the
/// builder has noted that already).
enum Stop {
    Reason(Reason),
    NotUtf8,
}

fn read_side<'a>(
    side: SpanSide,
    path: &'a [u8],
    bytes: &'a [u8],
    file_hunks: &[ModelHunk],
    hunk_base: usize,
) -> Result<SideRead<'a>, Stop> {
    let text = std::str::from_utf8(bytes).map_err(|_| Stop::NotUtf8)?;
    let doc = parse_markdown(text).map_err(|stop| match stop {
        MdStop::SideTooLarge | MdStop::Cancelled | MdStop::NodeBudget => {
            Stop::Reason(Reason::ParseBudgetExceeded)
        }
    })?;
    let clauses = clauses_of(text, &doc).map_err(|stop| match stop {
        ClauseStop::Budget => Stop::Reason(Reason::ClauseBudgetExceeded),
    })?;
    let ranges = file_hunks
        .iter()
        .enumerate()
        .filter_map(|(i, h)| {
            let (start, len) = side_range(h, side)?;
            Some((hunk_base.saturating_add(i), start, len))
        })
        .collect();
    Ok(SideRead {
        side,
        path,
        text,
        doc,
        path_cost: json_len(&escape_text(path)).saturating_add(path.len().saturating_mul(2)),
        clauses,
        diff_lines: has_lone_cr(bytes).then(|| DiffLines::of(bytes)),
        ranges,
    })
}

/// Whether a `\r` is not followed by `\n`.
fn has_lone_cr(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .enumerate()
        .any(|(i, &b)| b == b'\r' && bytes.get(i + 1) != Some(&b'\n'))
}

/// Where the lines of the diff end in a side: the byte offset of each `\n`, in
/// order. Built in one pass for a side with a lone `\r`, so a clause is placed
/// by two searches and not by a scan from the file start.
struct DiffLines {
    newlines: Vec<usize>,
}

impl DiffLines {
    fn of(bytes: &[u8]) -> Self {
        line_steps(bytes.len());
        let newlines = bytes
            .iter()
            .enumerate()
            .filter_map(|(i, &b)| (b == b'\n').then_some(i))
            .collect();
        DiffLines { newlines }
    }

    /// The number of `\n` before byte `at`: the line a byte is on.
    fn line_of(&self, at: usize) -> usize {
        // The probes of a binary search: the bits of the length, and one more.
        line_steps(1 + (usize::BITS - self.newlines.len().leading_zeros()) as usize);
        self.newlines.partition_point(|&n| n < at)
    }

    /// The first line and the number of lines of a byte range, counting a line
    /// as the line diff does: it ends at `\n` only.
    fn lines_of(&self, range: &Range<usize>) -> (usize, usize) {
        let first = self.line_of(range.start);
        let last = self.line_of(range.end.saturating_sub(1).max(range.start));
        (first, last - first + 1)
    }
}

/// A clause of a side, placed on the lines of the diff: its first line, its line
/// count and the hunks (by model index) whose changed lines it meets.
struct Placed {
    start: usize,
    len: usize,
    meets: Vec<usize>,
}

/// Places every clause of a side on the lines of the diff.
fn place(read: &SideRead<'_>) -> Vec<Placed> {
    read.clauses
        .items
        .iter()
        .map(|clause| {
            let (start, len) = match &read.diff_lines {
                Some(lines) => lines.lines_of(&clause.range),
                None => (clause.lines.0 as usize, clause.lines.1 as usize),
            };
            Placed {
                start,
                len,
                meets: meeting(&read.ranges, start, len),
            }
        })
        .collect()
}

/// One clause of a unit: where it is (the side, 0 for the base and 1 for the head,
/// and its index), the side it was read from, the clause and its place on the
/// lines of the diff.
struct End<'r, 'a> {
    side: usize,
    index: usize,
    read: &'r SideRead<'a>,
    clause: &'r Clause,
    placed: &'r Placed,
}

/// Matches the clauses of the two sides of a file under the work counters: a
/// counter for this pair, charged to the model's. `Err` when either passes its
/// limit (`MatchStop::Budget`): the file then has no node.
fn match_file(
    old: Option<&SideRead<'_>>,
    new: Option<&SideRead<'_>>,
    work: &mut Work,
) -> Result<Matching, MatchStop> {
    fn input<'a>(read: Option<&'a SideRead<'_>>) -> (&'a [Clause], &'a str) {
        match read {
            Some(r) => (&r.clauses.items, r.text),
            None => (&[], ""),
        }
    }
    let ((bc, bt), (hc, ht)) = (input(old), input(new));
    // A file with one side too goes through the matcher, which costs it one
    // unit: a model whose work is spent gives every later file the reason.
    let mut pair = work.pair();
    let found = match_clauses(
        &SideInput {
            clauses: bc,
            text: bt,
        },
        &SideInput {
            clauses: hc,
            text: ht,
        },
        &mut pair,
    );
    work.charge(&pair)?;
    found
}

impl From<Via> for ClauseVia {
    fn from(v: Via) -> ClauseVia {
        match v {
            Via::SectionExact => ClauseVia::SectionExact,
            Via::BlockExact => ClauseVia::BlockExact,
            Via::Label => ClauseVia::Label,
            Via::BlockSimilar => ClauseVia::BlockSimilar,
        }
    }
}

impl From<Relation> for ClauseRelation {
    fn from(r: Relation) -> ClauseRelation {
        match r {
            Relation::InPlace => ClauseRelation::InPlace,
            Relation::Moved => ClauseRelation::Moved,
            Relation::Reordered => ClauseRelation::Reordered,
        }
    }
}

/// The `clause_matches` edge of a pair: from the head clause to the base clause,
/// with the base span first. Deterministic when the texts are equal, else
/// approximate (`Edge::new_match` refuses any other choice).
fn match_edge(head: &str, base: &str, spans: [Span; 2], matched: ClauseMatch) -> Option<Edge> {
    let provenance = if matched.text_equal {
        Provenance::Deterministic
    } else {
        Provenance::Approximate
    };
    Edge::new_match(
        head.to_owned(),
        base.to_owned(),
        provenance,
        spans.to_vec(),
        matched,
    )
}

/// The nodes, `in_clause` edges and `clause_matches` edges of the changed
/// governance Markdown files.
///
/// For each file the stage reads both sides, matches their clauses and takes the
/// clauses in *units*: a clause that meets a hunk and has no partner is a unit of
/// its own, and a pair of which one clause at least meets a hunk is one unit of
/// two nodes, their `in_clause` edges and the `clause_matches` edge. A unit is
/// made whole or not at all, and the stage stops at the first that would pass a
/// cap. A pair of clauses that no hunk meets is no unit: no node, no edge.
pub(crate) fn clause_graph(
    inputs: &[MdFile],
    paths: &[FilePaths],
    hunks: &[ModelHunk],
    work: &mut Work,
) -> ClauseGraph {
    let mut out = ClauseGraph::default();
    let (node_cap, edge_cap, byte_cap) = (clause_node_cap(), clause_edge_cap(), clause_byte_cap());
    let mut byte_total = 0usize;
    'files: for input in inputs {
        let Some(&(old_path, new_path)) = paths.get(input.file) else {
            continue;
        };
        let Some(file_hunks) =
            hunks.get(input.hunk_base..input.hunk_base.saturating_add(input.hunk_len))
        else {
            continue;
        };
        // Both sides are read before a node is made: a side that trips leaves
        // the file with its reason and no node.
        let mut sides: Vec<SideRead<'_>> = Vec::with_capacity(2);
        for (side, path, bytes) in [
            (SpanSide::Old, old_path, input.old.as_deref()),
            (SpanSide::New, new_path, input.new.as_deref()),
        ] {
            let (Some(path), Some(bytes)) = (path, bytes) else {
                continue;
            };
            match read_side(side, path, bytes, file_hunks, input.hunk_base) {
                Ok(read) => sides.push(read),
                Err(Stop::Reason(reason)) => {
                    out.reasons.push((input.file, reason));
                    continue 'files;
                }
                Err(Stop::NotUtf8) => continue 'files,
            }
        }
        let side_of = |side: SpanSide| sides.iter().find(|r| r.side == side);
        let (old, new) = (side_of(SpanSide::Old), side_of(SpanSide::New));
        // The matcher ran out of work: the file keeps its plain hunks and has
        // no node on either side (I6), like a file that tripped a bound above.
        let Ok(mut matching) = match_file(old, new, work) else {
            out.reasons.push((input.file, Reason::ClauseBudgetExceeded));
            continue 'files;
        };
        #[cfg(test)]
        if BREAK_PAIRS.with(|c| c.get()) {
            for p in &mut matching.pairs {
                p.score_milli = if p.text_equal { 999 } else { 1000 };
            }
        }
        #[cfg(not(test))]
        let _ = &mut matching;
        let placed: [Vec<Placed>; 2] = [
            old.map(place).unwrap_or_default(),
            new.map(place).unwrap_or_default(),
        ];
        // The pair of each clause, as an index into `matching.pairs`.
        let mut pair_of: [Vec<usize>; 2] = [
            vec![NO_PAIR; placed[0].len()],
            vec![NO_PAIR; placed[1].len()],
        ];
        let [by_base, by_head] = &mut pair_of;
        for (k, p) in matching.pairs.iter().enumerate() {
            if let (Some(b), Some(h)) = (by_base.get_mut(p.base), by_head.get_mut(p.head)) {
                *b = k;
                *h = k;
            }
        }
        let mut done: [Vec<bool>; 2] = [vec![false; placed[0].len()], vec![false; placed[1].len()]];
        let reads = [old, new];
        // The clause `index` of side `side` (0 for the base, 1 for the head),
        // with where it lies, or `None` for an index that is not there.
        let end = |side: usize, index: usize| -> Option<End<'_, '_>> {
            let read = (*reads.get(side)?)?;
            Some(End {
                side,
                index,
                read,
                clause: read.clauses.items.get(index)?,
                placed: placed.get(side)?.get(index)?,
            })
        };
        for (side, read) in [(0usize, old), (1usize, new)] {
            let Some(read) = read else { continue };
            for i in 0..read.clauses.items.len() {
                if done[side].get(i).copied().unwrap_or(true) {
                    continue;
                }
                let Some(me) = end(side, i) else { continue };
                // A pair is a unit when a hunk meets one clause of it at least.
                let pair = pair_of[side]
                    .get(i)
                    .and_then(|&k| matching.pairs.get(k))
                    .filter(|p| {
                        let meets = |side: usize, i: usize| {
                            end(side, i).is_some_and(|e| !e.placed.meets.is_empty())
                        };
                        meets(0, p.base) || meets(1, p.head)
                    });
                if me.placed.meets.is_empty() && pair.is_none() {
                    continue;
                }
                let span_of = |e: &End<'_, '_>| Span {
                    file: input.file,
                    side: e.read.side,
                    start: e.placed.start,
                    len: e.placed.len,
                };
                // The match edge is built before any node is made or any state
                // is set: a pair is `modified` only with its edge. An edge that
                // `Edge::new_match` refuses leaves two ordinary units, `removed`
                // and `added`, and a clause that no hunk meets is then no node.
                let mut ends: Vec<End<'_, '_>> = vec![me];
                let mut matched_edge: Option<Edge> = None;
                if let Some(p) = pair {
                    let (Some(b), Some(h)) = (end(0, p.base), end(1, p.head)) else {
                        continue;
                    };
                    matched_edge = match_edge(
                        &clause_id(h.read.path, h.read.side, h.clause),
                        &clause_id(b.read.path, b.read.side, b.clause),
                        [span_of(&b), span_of(&h)],
                        ClauseMatch {
                            via: p.via.into(),
                            similarity_milli: p.score_milli,
                            text_equal: p.text_equal,
                            relation: p.relation.into(),
                            ambiguous: p.ambiguous,
                        },
                    );
                    if matched_edge.is_some() {
                        ends = vec![b, h];
                    }
                }
                if matched_edge.is_none() && ends.first().is_none_or(|e| e.placed.meets.is_empty())
                {
                    continue;
                }
                let edges_n = ends
                    .iter()
                    .fold(usize::from(matched_edge.is_some()), |sum, e| {
                        sum.saturating_add(e.placed.meets.len())
                    });
                if out.nodes.len().saturating_add(ends.len()) > node_cap {
                    out.incomplete.push("clause_nodes");
                    break 'files;
                }
                if out.edges.len().saturating_add(edges_n) > edge_cap {
                    out.incomplete.push("clause_edges");
                    break 'files;
                }
                // The wording of each node is read before the byte budget is
                // checked, since it is part of what a node costs (M3.3). Only the
                // unit that is about to be made is read, and a unit that a cap
                // refuses ends the stage.
                let wordings = unit_wording(&ends, matched_edge.is_some());
                // The cost of each node comes from the chain, in O(1), before
                // anything is copied: a unit that is refused copies nothing,
                // however deep it is.
                let cost = ends.iter().zip(&wordings).fold(0usize, |sum, (e, w)| {
                    sum.saturating_add(stage_cost(e.read, e.clause, w.as_ref()))
                });
                if byte_total.saturating_add(cost) > byte_cap {
                    out.incomplete.push("clause_bytes");
                    break 'files;
                }
                byte_total = byte_total.saturating_add(cost);
                for (e, wording) in ends.iter().zip(wordings) {
                    if let Some(flag) = done.get_mut(e.side).and_then(|d| d.get_mut(e.index)) {
                        *flag = true;
                    }
                    let span = span_of(e);
                    let id = clause_id(e.read.path, e.read.side, e.clause);
                    let state = match (matched_edge.is_some(), e.read.side) {
                        (true, _) => DocState::Modified,
                        (false, SpanSide::Old) => DocState::Removed,
                        (false, SpanSide::New) => DocState::Added,
                    };
                    out.nodes
                        .push(node(e.read, e.clause, id.clone(), span, state, wording));
                    for &hunk in &e.placed.meets {
                        let Some(h) = hunks.get(hunk).filter(|h| h.file == input.file) else {
                            continue;
                        };
                        out.edges.extend(Edge::new(
                            EdgeKind::InClause,
                            h.id.clone(),
                            id.clone(),
                            Provenance::Deterministic,
                            vec![span],
                            1,
                            None,
                        ));
                    }
                }
                out.edges.extend(matched_edge);
            }
        }
    }
    // The exact pass across the files of the model. A stage that has stopped at a
    // cap has stopped: it pairs nothing more.
    if out.incomplete.is_empty() {
        pair_across_files(&mut out, edge_cap);
    }
    out.incomplete.sort_unstable();
    out.incomplete.dedup();
    #[cfg(test)]
    WORK_USED.with(|c| c.set(work.used));
    out
}

/// The exact pass across files (M3.2): a clause that was left removed and one
/// that was left added, of the same kind and the same text digest, unique among
/// the removed and among the added clauses of the whole model, in two files, are
/// a pair, `block_exact` and `moved`. Only clauses that have a node take part:
/// they meet a hunk, so the pair has a hunk at both ends.
fn pair_across_files(out: &mut ClauseGraph, edge_cap: usize) {
    let mut at: Vec<usize> = Vec::new();
    let mut loose: Vec<Loose<'_>> = Vec::new();
    for (k, n) in out.nodes.iter().enumerate() {
        let (Some(c), true) = (
            n.clause.as_ref(),
            matches!(n.state, DocState::Added | DocState::Removed),
        ) else {
            continue;
        };
        at.push(k);
        loose.push(Loose {
            kind: c.block_kind,
            digest: &c.text_digest,
            file: c.span.file,
            side: c.side,
        });
    }
    let found: Vec<(usize, usize)> = cross_pairs(&loose)
        .into_iter()
        .filter_map(|(b, h)| Some((*at.get(b)?, *at.get(h)?)))
        .collect();
    drop(loose);
    for (b, h) in found {
        let (Some(base), Some(head)) = (out.nodes.get(b), out.nodes.get(h)) else {
            continue;
        };
        let (Some(bc), Some(hc)) = (base.clause.as_ref(), head.clause.as_ref()) else {
            continue;
        };
        // The edge is built first, and counted against the cap when it is made.
        // A pair is `modified` only with its edge: a refused edge leaves both
        // clauses as they were.
        let Some(edge) = match_edge(
            &head.id,
            &base.id,
            [bc.span, hc.span],
            ClauseMatch {
                via: ClauseVia::BlockExact,
                similarity_milli: 1000,
                text_equal: true,
                relation: ClauseRelation::Moved,
                ambiguous: false,
            },
        ) else {
            continue;
        };
        if out.edges.len().saturating_add(1) > edge_cap {
            out.incomplete.push("clause_edges");
            break;
        }
        out.edges.push(edge);
        for k in [b, h] {
            out.nodes[k].state = DocState::Modified;
            // The nodes were made `removed` and `added`, each with a class. A
            // pair of equal digests has none (M3.3): what is left is the modal
            // words of each node. The digest is the definition of `text_equal`
            // and of this pass, so it is kept. It folds Unicode white space that
            // the lexicon does not read as a gap (`must\u{a0}not`), so a pair of
            // this pass whose two texts read differently has no class either:
            // the texts are not at hand here (known gap, reported with M3.3).
            if let Some(fields) = out.nodes[k].clause.as_mut() {
                clear_classes(fields);
            }
        }
    }
}

/// Takes the classes, the rules, the confidence and the signals off a node, and
/// leaves its modal words. A node with no modal word is left with no wording.
fn clear_classes(f: &mut ClauseFields) {
    if let Some(w) = f.wording.as_mut() {
        w.classes.clear();
        w.rules.clear();
        w.confidence_milli = None;
        w.signals.clear();
        if w.modals.is_empty() {
            f.wording = None;
        }
    }
}

/// A clause that has a node, meets a hunk and has no partner: a candidate of the
/// exact pass across files.
pub(crate) struct Loose<'a> {
    pub kind: BlockKind,
    pub digest: &'a str,
    pub file: usize,
    pub side: SpanSide,
}

/// The removed and the added clauses (by index) of one kind and digest.
type Removed = (Vec<usize>, Vec<usize>);

/// The exact pass across files (M3.2): the pairs (index of the base clause, index
/// of the head clause) of the loose clauses of the model whose kind and text
/// digest are the same, unique among the removed ones and unique among the added
/// ones, and that are in two files. In the order of (kind, digest).
pub(crate) fn cross_pairs(loose: &[Loose<'_>]) -> Vec<(usize, usize)> {
    // The removed and the added clauses of each (kind, digest). A `BTreeMap`: the
    // order of the keys is the order of the pairs (I5).
    let mut groups: BTreeMap<(BlockKind, &str), Removed> = BTreeMap::new();
    for (i, l) in loose.iter().enumerate() {
        let entry = groups.entry((l.kind, l.digest)).or_default();
        match l.side {
            SpanSide::Old => entry.0.push(i),
            SpanSide::New => entry.1.push(i),
        }
    }
    groups
        .into_values()
        .filter_map(
            |(removed, added)| match (removed.as_slice(), added.as_slice()) {
                ([b], [h]) if loose[*b].file != loose[*h].file => Some((*b, *h)),
                _ => None,
            },
        )
        .collect()
}

/// The changed lines of a hunk on a side, as (first line, line count), or `None`
/// when it has none there: an insertion has no old lines and a deletion no new
/// ones, and an empty range meets nothing. The verifier reads the rule from here
/// (`graph_clause`), so the stage and the check cannot disagree.
pub(crate) fn side_range(h: &ModelHunk, side: SpanSide) -> Option<(usize, usize)> {
    let (start, len) = match side {
        SpanSide::Old => (h.old_start, h.old_len),
        SpanSide::New => (h.new_start, h.new_len),
    };
    (len > 0).then_some((start, len))
}

/// The hunks (by model index) whose changed lines meet the lines `start..start+len`.
/// `ranges` are sorted and do not overlap, so the first that can meet is found
/// by a search and the walk ends at the first that begins too late.
pub(crate) fn meeting(ranges: &[(usize, usize, usize)], start: usize, len: usize) -> Vec<usize> {
    let end = start.saturating_add(len);
    let first = ranges.partition_point(|&(_, s, l)| s.saturating_add(l) <= start);
    ranges
        .iter()
        .skip(first)
        .take_while(|&&(_, s, _)| s < end)
        .map(|&(hunk, _, _)| hunk)
        .collect()
}

/// What the stage charges for a clause to the byte budget, before it makes the
/// node: the bytes `node_bytes` counts of the node it would make.
///
/// It is read from the side and the clause without making the node: the path
/// (`path_cost`), the headings of the clause (the JSON length of each escaped
/// text, and its source as hex, which has nothing to escape) and the names of the
/// containers from the chain (`MdDoc::json_bytes`, O(1)). A test compares it with
/// `node_bytes` of the node that is made, which is what the verifier counts.
fn stage_cost(read: &SideRead<'_>, clause: &Clause, wording: Option<&Wording>) -> usize {
    let headings = clause.heading_text.iter().fold(0usize, |sum, h| {
        sum.saturating_add(json_len(&h.text))
            .saturating_add(h.source.len().saturating_mul(2))
    });
    read.path_cost
        .saturating_add(headings)
        .saturating_add(read.doc.json_bytes(clause.chain))
        .saturating_add(wording_bytes(wording))
}

/// The wording of each node of a unit, in the order of `ends`: the base clause
/// then the head clause of a pair, or the one clause of a unit that has no
/// partner.
///
/// Only a heading, a paragraph and a table row are read: the other kinds are
/// code, markup and metadata, which have no wording and an empty scan. A pair
/// puts its classes, rules, confidence and signals on the head node, and the
/// base node keeps its modal words only. A pair whose digests are equal has no
/// class. A clause with no partner is `added` (head side) or `removed` (base
/// side) when it has a modal word. A node has wording when it has a modal word
/// or a class.
fn unit_wording(ends: &[End<'_, '_>], paired: bool) -> Vec<Option<Wording>> {
    let mut steps = 0u64;
    let texts: Vec<&str> = ends
        .iter()
        .map(|e| match e.clause.kind {
            BlockKind::Heading | BlockKind::Paragraph | BlockKind::TableRow => {
                e.read.text.get(e.clause.range.clone()).unwrap_or_default()
            }
            _ => "",
        })
        .collect();
    let scans: Vec<Scan> = texts.iter().map(|t| scan(t, &mut steps)).collect();
    let judged: Vec<Judgement> = match (ends, texts.as_slice(), scans.as_slice(), paired) {
        ([b, h], [bt, ht], [bs, hs], true) => {
            // Equal digests mean equal text up to white space, which the matcher
            // calls `text_equal`. The lexicon reads fewer white space bytes than
            // the digest folds (`must\u{a0}not` is a plain `must`), so the
            // digest alone cannot say that the wording is the same: the pair is
            // skipped only when its modal words are the same too. A pair of
            // equal text is skipped by `judge_pair` itself.
            let same_reading = b.clause.text_digest == h.clause.text_digest
                && bs.found.len() == hs.found.len()
                && bs
                    .found
                    .iter()
                    .zip(&hs.found)
                    .all(|(x, y)| x.entry == y.entry);
            let head = if same_reading {
                Judgement::default()
            } else {
                judge_pair(bt, ht, bs, hs, &mut steps)
            };
            vec![Judgement::default(), head]
        }
        _ => ends
            .iter()
            .zip(&scans)
            .map(|(e, sc)| {
                judge_alone(
                    sc,
                    match e.read.side {
                        SpanSide::Old => Side::Base,
                        SpanSide::New => Side::Head,
                    },
                )
            })
            .collect(),
    };
    wording_steps(steps);
    // The byte offset in the file of the start of the clause on each side of a
    // pair, which the signals of the head node are relative to.
    let start = |side: Side| match (side, ends) {
        (Side::Base, [b, _]) => b.clause.range.start,
        (Side::Head, [_, h]) => h.clause.range.start,
        _ => 0,
    };
    ends.iter()
        .zip(&scans)
        .zip(judged)
        .map(|((e, sc), j)| {
            let modals: Vec<Modal> = sc
                .found
                .iter()
                .take(MAX_MODALS)
                .filter_map(|f| {
                    Some(Modal {
                        start: e.clause.range.start.saturating_add(f.range.start),
                        len: f.range.len(),
                        entry: ENTRIES.get(f.entry)?.id.to_owned(),
                        confidence_milli: f.confidence_milli,
                    })
                })
                .collect();
            let has_class = !j.classes.is_empty();
            (!modals.is_empty() || has_class).then(|| Wording {
                classes: j.classes.iter().map(|&c| c.into()).collect(),
                rules: j.rules.iter().map(|&r| r.into()).collect(),
                confidence_milli: j.confidence_milli,
                modals,
                modals_cut: (sc.found.len() > MAX_MODALS).then_some(true),
                signals: j
                    .signals
                    .iter()
                    .map(|x| WordingSignal {
                        rule: x.rule.into(),
                        side: match x.side {
                            Side::Base => SpanSide::Old,
                            Side::Head => SpanSide::New,
                        },
                        start: start(x.side).saturating_add(x.range.start),
                        len: x.range.len(),
                    })
                    .collect(),
            })
        })
        .collect()
}

impl From<Class> for WordingClass {
    fn from(c: Class) -> WordingClass {
        match c {
            Class::Added => WordingClass::Added,
            Class::Removed => WordingClass::Removed,
            Class::Strengthened => WordingClass::Strengthened,
            Class::Weakened => WordingClass::Weakened,
            Class::Rescoped => WordingClass::Rescoped,
            Class::Reversed => WordingClass::Reversed,
        }
    }
}

impl From<Rule> for WordingRule {
    fn from(r: Rule) -> WordingRule {
        match r {
            Rule::Add => WordingRule::Add,
            Rule::Remove => WordingRule::Remove,
            Rule::Up => WordingRule::Up,
            Rule::Down => WordingRule::Down,
            Rule::UpMax => WordingRule::UpMax,
            Rule::DownMax => WordingRule::DownMax,
            Rule::AddModal => WordingRule::AddModal,
            Rule::RemoveModal => WordingRule::RemoveModal,
            Rule::Flip => WordingRule::Flip,
            Rule::ScopeCondition => WordingRule::ScopeCondition,
            Rule::ScopeQuantifier => WordingRule::ScopeQuantifier,
            Rule::ScopeReference => WordingRule::ScopeReference,
        }
    }
}

fn node(
    read: &SideRead<'_>,
    clause: &Clause,
    id: String,
    span: Span,
    state: DocState,
    wording: Option<Wording>,
) -> Node {
    Node {
        kind: NodeKind::Clause,
        id,
        path: escape_text(read.path),
        path_bytes_hex: hex(read.path),
        state,
        symbol: None,
        clause: Some(ClauseFields {
            side: read.side,
            block_kind: clause.kind,
            containers: read.doc.containers(clause.chain),
            heading_path: clause
                .heading_text
                .iter()
                .map(|h| h.text.to_string())
                .collect(),
            heading_path_hex: clause
                .heading_text
                .iter()
                .map(|h| hex(h.source.as_bytes()))
                .collect(),
            heading_cut: clause.heading_text.iter().any(|h| h.cut).then_some(true),
            text_digest: hex(&clause.text_digest),
            span,
            byte_start: clause.range.start,
            byte_len: clause.range.len(),
            wording,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::graph::{EdgeKind, NodeKind};
    use crate::model::markdown::MAX_MARKDOWN_SIDE_BYTES;
    use crate::{Model, Options, build_model};
    use review_testkit::{RepoBuilder, Scenario, clause_matches, governance_clauses};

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

    fn with_byte_cap<T>(bytes: usize, f: impl FnOnce() -> T) -> T {
        CLAUSE_BYTES.with(|c| c.set(bytes));
        let out = f();
        CLAUSE_BYTES.with(|c| c.set(MAX_CLAUSE_BYTES));
        out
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

    /// The units of `governance_clauses`, in the order the stage takes them, as
    /// (nodes, edges). A pair of reworded paragraphs is two nodes with three
    /// edges (an `in_clause` edge for each end, and the match); every other clause
    /// is one node with its one `in_clause` edge. A unit is made whole or not at
    /// all (M3.2), and the stage stops at the first that does not fit.
    const UNITS: [(usize, usize); 13] = [
        (2, 3), // AGENTS.md: the reworded paragraph
        (1, 1), // the removed row
        (1, 1), // the added heading
        (1, 1), // the added paragraph
        (2, 3), // 0100: the reworded paragraph
        (1, 1), // 0101, deleted: three clauses
        (1, 1),
        (1, 1),
        (1, 1), // 0102, added: four clauses
        (1, 1),
        (1, 1),
        (1, 1),
        (2, 3), // 0103, renamed: the reworded paragraph
    ];

    /// What the stage keeps under a cap: the units that fit in order, stopping at
    /// the first that does not. `pick` is the part of a unit the cap counts.
    fn kept(cap: usize, pick: impl Fn((usize, usize)) -> usize) -> (usize, usize) {
        let (mut nodes, mut edges, mut used) = (0, 0, 0);
        for unit in UNITS {
            used += pick(unit);
            if used > cap {
                break;
            }
            nodes += unit.0;
            edges += unit.1;
        }
        (nodes, edges)
    }

    /// The `in_clause` and `clause_matches` edges, which the edge cap counts.
    fn stage_edges(m: &Model) -> usize {
        m.edges
            .iter()
            .filter(|e| matches!(e.kind, EdgeKind::InClause | EdgeKind::ClauseMatches))
            .count()
    }

    /// Whether the model has a `clause_matches` edge.
    fn has_pairs(m: &Model) -> bool {
        m.edges.iter().any(|e| e.kind == EdgeKind::ClauseMatches)
    }

    /// The clause nodes of the model.
    fn clause_nodes_of(m: &Model) -> Vec<&Node> {
        m.nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Clause)
            .collect()
    }

    #[test]
    fn the_units_are_the_stage_of_governance_clauses() {
        let m = build(&governance_clauses());
        assert_eq!(
            UNITS.iter().fold((0, 0), |a, u| (a.0 + u.0, a.1 + u.1)),
            (16, 19)
        );
        assert_eq!((counts(&m).0, stage_edges(&m)), (16, 19));
    }

    #[test]
    fn past_the_node_cap_the_stage_stops_and_says_clause_nodes() {
        let s = governance_clauses();
        for cap in 0..=17 {
            let m = with_caps(cap, 50_000, || {
                built_and_conserved(&s, &format!("cap {cap}"))
            });
            let want = kept(cap, |u| u.0);
            assert_eq!((counts(&m).0, stage_edges(&m)), want, "cap {cap}");
            assert!(counts(&m).0 <= cap, "cap {cap}");
            assert_eq!(has(&m, "clause_nodes"), cap < 16, "cap {cap}");
            assert!(!has(&m, "clause_edges"), "cap {cap}");
        }
        // A pair is two nodes: a cap of one makes no node.
        let m = with_caps(1, 50_000, || build(&s));
        assert_eq!(counts(&m).0, 0);
    }

    #[test]
    fn past_the_edge_cap_the_stage_stops_and_says_clause_edges() {
        let s = governance_clauses();
        for cap in 0..=20 {
            let m = with_caps(20_000, cap, || {
                built_and_conserved(&s, &format!("cap {cap}"))
            });
            let want = kept(cap, |u| u.1);
            assert_eq!((counts(&m).0, stage_edges(&m)), want, "cap {cap}");
            assert!(stage_edges(&m) <= cap, "cap {cap}");
            assert_eq!(has(&m, "clause_edges"), cap < 19, "cap {cap}");
            assert!(!has(&m, "clause_nodes"), "cap {cap}");
        }
    }

    /// A unit is made with all its edges or not at all: a pair is two nodes, two
    /// `in_clause` edges and the match, and a code block that meets two hunks has
    /// two edges.
    #[test]
    fn a_pair_that_would_pass_the_edge_cap_with_its_edges_is_not_made() {
        let block = |a: &str, e: &str| {
            format!("# Notes\n\n```\n{a}\nline b\nline c\nline d\n{e}\n```\n").into_bytes()
        };
        let mut repo = RepoBuilder::new();
        repo.write("docs/adr/0500-block.md", &block("line a", "line e"));
        let base = repo.commit("base");
        repo.write("docs/adr/0500-block.md", &block("line A", "line E"));
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        // The code block is a pair: two nodes, two `in_clause` edges each (two
        // hunks), and the match.
        let m = build(&s);
        assert_eq!((counts(&m), stage_edges(&m)), ((2, 4), 5));
        assert!(!has(&m, "clause_edges"));
        let m = with_caps(20_000, 5, || build(&s));
        assert_eq!((counts(&m), stage_edges(&m)), ((2, 4), 5));
        assert!(!has(&m, "clause_edges"));
        // One edge short: neither node is made, and the model says so.
        let m = with_caps(20_000, 4, || build(&s));
        assert_eq!((counts(&m), stage_edges(&m)), ((0, 0), 0));
        assert!(has(&m, "clause_edges"));
    }

    // ---- caps against pairs, swept ---------------------------------------------

    fn conserved(s: &Scenario, m: &Model, what: &str) {
        crate::check_conservation(s.repo.path(), m, &Options::default())
            .unwrap_or_else(|e| panic!("{what}: {e}"));
    }

    /// A build that the check accepts. Run it inside the closure of a cap: the
    /// recompute of the check reads the same caps as the build.
    fn built_and_conserved(s: &Scenario, what: &str) -> Model {
        let m = build(s);
        conserved(s, &m, what);
        m
    }

    /// Every clause node of `m` that is `modified` is an end of a match edge,
    /// every end of a match edge is a node, and no match edge has an end that is
    /// not `modified`: a cap never leaves half a pair.
    fn no_half_pairs(m: &Model, what: &str) {
        let ids: std::collections::BTreeSet<&str> = m
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::ClauseMatches)
            .flat_map(|e| [e.from.as_str(), e.to.as_str()])
            .collect();
        for e in m.edges.iter().filter(|e| e.kind == EdgeKind::ClauseMatches) {
            for id in [&e.from, &e.to] {
                assert!(
                    m.nodes.iter().any(|n| n.id == *id),
                    "{what}: an end is no node"
                );
            }
        }
        for n in m.nodes.iter().filter(|n| n.kind == NodeKind::Clause) {
            assert_eq!(
                n.state == crate::model::graph::DocState::Modified,
                ids.contains(n.id.as_str()),
                "{what}: {}",
                n.path
            );
        }
    }

    #[test]
    fn no_cap_leaves_half_a_pair_and_every_capped_model_is_conserved() {
        let s = clause_matches();
        let full = build(&s);
        let (nodes, edges) = (counts(&full).0, stage_edges(&full));
        assert!(
            nodes >= 20 && edges >= 30,
            "a floor: {nodes} nodes, {edges} edges"
        );
        assert!(!has(&full, "clause_nodes") && !has(&full, "clause_edges"));
        for cap in 0..=nodes + 1 {
            let what = format!("nodes cap {cap}");
            let m = with_caps(cap, 50_000, || built_and_conserved(&s, &what));
            assert!(counts(&m).0 <= cap, "{what}");
            assert_eq!(has(&m, "clause_nodes"), cap < nodes, "{what}");
            no_half_pairs(&m, &what);
        }
        for cap in 0..=edges + 1 {
            let what = format!("edges cap {cap}");
            let m = with_caps(20_000, cap, || built_and_conserved(&s, &what));
            assert!(stage_edges(&m) <= cap, "{what}");
            assert_eq!(has(&m, "clause_edges"), cap < edges, "{what}");
            no_half_pairs(&m, &what);
        }
        let total = byte_total(&full);
        for cap in [0, 1, total / 3, total / 2, total - 1] {
            let what = format!("bytes cap {cap}");
            let m = with_byte_cap(cap, || built_and_conserved(&s, &what));
            assert!(byte_total(&m) <= cap, "{what}");
            assert!(has(&m, "clause_bytes"), "{what}");
            no_half_pairs(&m, &what);
        }
    }

    /// A partner node is charged to the byte budget like any other node.
    #[test]
    fn a_partner_node_is_charged_to_the_caps() {
        let s = clause_matches();
        let full = build(&s);
        let partner = full
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Clause)
            .filter(|n| {
                !full
                    .edges
                    .iter()
                    .any(|e| e.kind == EdgeKind::InClause && e.to == n.id)
            })
            .count();
        assert!(partner >= 1, "the scenario has a partner node");
        // `byte_total` counts every clause node, partners included, and the cap
        // holds the total.
        let total = byte_total(&full);
        let at = with_byte_cap(total, || build(&s));
        assert_eq!(at.to_json(), full.to_json());
        let under = with_byte_cap(total - 1, || build(&s));
        assert!(has(&under, "clause_bytes"));
        assert!(byte_total(&under) < total);
    }

    /// The bytes of the clause nodes of a model, as the stage counts them.
    fn byte_total(m: &Model) -> usize {
        m.nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Clause)
            .map(node_bytes)
            .sum()
    }

    #[test]
    fn a_node_is_charged_its_path_its_hex_and_its_headings() {
        let m = build(&governance_clauses());
        let mut with_headings = 0;
        for n in m.nodes.iter().filter(|n| n.kind == NodeKind::Clause) {
            let f = n.clause.as_ref().expect("clause fields");
            let path = json_len(&n.path) + n.path_bytes_hex.len();
            assert!(path > 0);
            let containers = containers_bytes(&f.containers);
            assert_eq!(
                node_bytes(n),
                path + heading_bytes(f) + containers,
                "{}",
                n.path
            );
            with_headings += usize::from(heading_bytes(f) > 0);
        }
        assert!(with_headings > 0, "some node has a heading above it");
    }

    /// The JSON of a container name is its length and two quotes, and a comma
    /// follows each entry. Compared with serde_json for every variant, so a new
    /// variant is checked as soon as it is in `Container::ALL` (the schema test
    /// makes sure it is).
    #[test]
    fn a_container_is_charged_the_length_of_its_json_name_and_a_comma() {
        for &c in Container::ALL {
            let json = serde_json::to_string(&c).expect("a container is JSON");
            assert_eq!(container_json_len(c), json.len(), "{json}");
            assert_eq!(containers_bytes(&[c]), json.len() + 1, "{json}");
        }
        assert_eq!(container_json_len(Container::ListItem), 11);
        assert_eq!(container_json_len(Container::BlockQuote), 13);
        assert_eq!(container_json_len(Container::FootnoteDefinition), 21);
        assert_eq!(containers_bytes(&[]), 0);
        let each: usize = Container::ALL
            .iter()
            .map(|c| serde_json::to_string(c).expect("json").len() + 1)
            .sum();
        assert_eq!(containers_bytes(Container::ALL), each);
        let twice = [
            Container::BlockQuote,
            Container::ListItem,
            Container::BlockQuote,
        ];
        assert_eq!(containers_bytes(&twice), 14 + 12 + 14);
    }

    /// A node is charged for the names in its `containers`: the sum of the JSON
    /// of each entry and a comma, on top of its path and headings.
    #[test]
    fn a_node_is_charged_its_containers_by_the_json_of_each_name() {
        let m = build(&governance_clauses());
        let mut nested = 0;
        for n in m.nodes.iter().filter(|n| n.kind == NodeKind::Clause) {
            let f = n.clause.as_ref().expect("clause fields");
            let names: usize = f
                .containers
                .iter()
                .map(|c| serde_json::to_string(c).expect("json").len() + 1)
                .sum();
            let rest = json_len(&n.path) + n.path_bytes_hex.len() + heading_bytes(f);
            assert_eq!(node_bytes(n), rest + names, "{}", n.path);
            nested += usize::from(names > 0);
        }
        assert!(nested > 0, "some clause is inside a quote or an item");
    }

    /// A clause 100,000 quotes deep lists 100,000 names, 14 bytes each in JSON.
    /// The byte budget charges them: a cap under their total stops the stage,
    /// and a cap at it does not.
    #[test]
    fn a_clause_nested_100000_quotes_deep_is_charged_for_its_containers() {
        let deep = format!("{}text\n", "> ".repeat(100_000));
        let mut repo = RepoBuilder::new();
        repo.write("AGENTS.md", b"# Rules\n");
        let base = repo.commit("base");
        repo.write("AGENTS.md", deep.as_bytes());
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let m = build(&s);
        let at = m
            .nodes
            .iter()
            .find(|n| {
                n.clause
                    .as_ref()
                    .is_some_and(|f| f.containers.len() == 100_000)
            })
            .expect("the clause nested 100,000 deep");
        assert_eq!(
            node_bytes(at),
            json_len(&at.path) + at.path_bytes_hex.len() + 100_000 * 14
        );
        let total = byte_total(&m);
        assert!(total >= 1_400_000, "{total}");
        let nodes = counts(&m).0;
        assert!(!has(&m, "clause_bytes"));
        crate::check_conservation(s.repo.path(), &m, &Options::default()).expect("conserved");
        // At the total there is no excess.
        let kept = with_byte_cap(total, || build(&s));
        assert_eq!(kept.to_json(), m.to_json());
        // One byte under it, the stage stops and the nodes it made fit the cap.
        let cap = total - 1;
        let short = with_byte_cap(cap, || {
            let short = build(&s);
            crate::check_conservation(s.repo.path(), &short, &Options::default())
                .expect("conserved");
            short
        });
        assert!(has(&short, "clause_bytes"));
        assert!(counts(&short).0 < nodes);
        assert_eq!(counts(&short).0, counts(&short).1);
        assert!(byte_total(&short) <= cap);
    }

    #[test]
    fn the_real_byte_budget_is_8_mib_and_a_json_byte_count_doubles_a_backslash_and_a_quote() {
        assert_eq!(MAX_CLAUSE_BYTES, 8 * 1024 * 1024);
        assert_eq!(json_len("abc"), 3);
        assert_eq!(json_len("a\\b\"c"), 5 + 2);
    }

    #[test]
    fn a_model_under_the_byte_budget_is_unchanged() {
        let s = governance_clauses();
        let m = build(&s);
        let total = byte_total(&m);
        assert!(total > 0, "the scenario has paths and headings");
        // At exactly the total there is no excess.
        let at = with_byte_cap(total, || build(&s));
        assert_eq!(at.to_json(), m.to_json());
        assert!(!has(&at, "clause_bytes"));
    }

    #[test]
    fn past_the_byte_budget_the_stage_stops_and_says_clause_bytes() {
        let s = governance_clauses();
        let full = byte_total(&build(&s));
        for cap in [0, 1, full / 2, full - 1] {
            let m = with_byte_cap(cap, || build(&s));
            let (nodes, edges) = counts(&m);
            assert!(has(&m, "clause_bytes"), "cap {cap}");
            assert!(!has(&m, "clause_nodes") && !has(&m, "clause_edges"));
            assert!(nodes < 16, "cap {cap}: {nodes} nodes");
            assert_eq!(edges, nodes, "each node keeps its one edge, cap {cap}");
            assert!(byte_total(&m) <= cap, "cap {cap}");
        }
    }

    /// Every node has a path, so a cap under the cost of the shortest path makes
    /// no node and says `clause_bytes`.
    #[test]
    fn a_cap_under_the_first_node_makes_no_node() {
        let s = governance_clauses();
        let m = with_byte_cap(1, || build(&s));
        assert_eq!(counts(&m), (0, 0));
        assert!(has(&m, "clause_bytes"));
    }

    /// Placing clauses on the lines of the diff costs a number of steps in the
    /// text, not one in the text for each clause: 5,000 paragraphs and 10,000 on
    /// one side with a lone CR take about twice the steps.
    #[test]
    fn placing_the_clauses_of_a_lone_cr_side_is_linear_in_the_text() {
        fn text(n: usize) -> String {
            (0..n)
                .map(|i| format!("paragraph {i:05} of the note\r\r"))
                .collect()
        }
        fn steps(n: usize) -> (u64, usize) {
            let mut repo = RepoBuilder::new();
            repo.write("AGENTS.md", b"# Rules\r");
            let base = repo.commit("base");
            repo.write("AGENTS.md", text(n).as_bytes());
            let head = repo.commit("head");
            let s = Scenario { repo, base, head };
            LINE_STEPS.with(|c| c.set(0));
            let m = build(&s);
            (LINE_STEPS.with(|c| c.get()), counts(&m).0)
        }
        let (small, small_nodes) = steps(5_000);
        let (large, large_nodes) = steps(10_000);
        assert!(small_nodes >= 5_000 && large_nodes >= 10_000);
        assert!(small >= 5_000, "the steps are counted: {small}");
        assert!(
            large <= small * 2 + 1_000,
            "{small} steps for 5,000 clauses and {large} for 10,000"
        );
    }

    /// The lines of the first scan, which the index replaces: the number of
    /// `\n` before the start and before the last byte.
    fn scanned(text: &str, range: &Range<usize>) -> (usize, usize) {
        let before = |at: usize| {
            text.as_bytes()[..at]
                .iter()
                .filter(|&&c| c == b'\n')
                .count()
        };
        let first = before(range.start);
        let last = before(range.end.saturating_sub(1).max(range.start));
        (first, last - first + 1)
    }

    #[test]
    fn the_newline_index_places_every_range_as_the_scan_did() {
        for text in [
            "",
            "\n",
            "a",
            "a\r\rb\n\nc\r",
            "\n\n\na\n",
            "ab\r\ncd\re\n",
            "x\ny",
        ] {
            let index = DiffLines::of(text.as_bytes());
            for start in 0..=text.len() {
                for end in start..=text.len() {
                    // `0..0` is no clause; the scan and the index agree on it anyway.
                    let range = start..end;
                    assert_eq!(
                        index.lines_of(&range),
                        scanned(text, &range),
                        "{text:?} {range:?}"
                    );
                }
            }
        }
    }

    // ---- F1 of the review of M3.1: deep nesting and the byte budget -------------

    /// A repository with `AGENTS.md` that becomes `head`.
    fn agents_becomes(head: &str) -> Scenario {
        let mut repo = RepoBuilder::new();
        repo.write("AGENTS.md", b"# Rules\n");
        let base = repo.commit("base");
        repo.write("AGENTS.md", head.as_bytes());
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    /// Only the nodes that the stage makes copy their containers. With the byte
    /// cap at the heading and three lazy lines and a half, the next line is
    /// refused by its cost, which comes from the chain without a copy: the stage
    /// has copied the containers of three nodes and no more.
    #[test]
    fn a_node_is_costed_before_its_containers_are_copied() {
        use crate::model::markdown::{CONTAINER_ENTRIES, heavy, lazy_definitions};
        let _heavy = heavy();
        let (d, n) = (60_000, 20_000);
        let s = agents_becomes(&lazy_definitions(d, n));
        // The removed heading `# Rules` of the base side is the first node: it
        // costs the path and its hex, 27 bytes. Each lazy line costs that and 14
        // bytes for each quote (13 for the name and one for the comma).
        let (heading, each) = (27, 14 * d + 27);
        let cap = heading + 3 * each + each / 2;
        let (m, copied) = with_byte_cap(cap, || {
            CONTAINER_ENTRIES.with(|c| c.set(0));
            let m = build(&s);
            let copied = CONTAINER_ENTRIES.with(|c| c.get());
            crate::check_conservation(s.repo.path(), &m, &Options::default()).expect("conserved");
            (m, copied)
        });
        assert!(has(&m, "clause_bytes"), "{:?}", m.graph.incomplete);
        assert_eq!(counts(&m), (4, 4), "the heading and three lazy lines");
        assert_eq!(byte_total(&m), heading + 3 * each);
        assert_eq!(
            copied,
            3 * d as u64,
            "the three nodes copied their containers, the fourth did not"
        );
    }

    /// The cost the stage charges is `node_bytes` of the node it then makes, for a
    /// deep clause, a clause under headings and a path that escapes.
    #[test]
    fn the_cost_the_stage_charges_is_the_node_bytes_of_the_node_it_makes() {
        let text = format!(
            "# Title with \"quotes\" and a \\ back\u{1}slash\n\n## Sub\n\n{}deep clause\n\n- item\n\n> quote\n",
            "> ".repeat(5_000)
        );
        let mut deep = 0;
        for path in [
            &b"docs/adr/0001-a.md"[..],
            b"docs/a\\b\"c.md",
            b"\xff/\x01.md",
        ] {
            let read = read_side(SpanSide::Old, path, text.as_bytes(), &[], 0)
                .unwrap_or_else(|_| panic!("reads"));
            assert!(read.clauses.items.len() > 4);
            for clause in &read.clauses.items {
                let span = Span {
                    file: 0,
                    side: SpanSide::Old,
                    start: 0,
                    len: 1,
                };
                let id = clause_id(path, SpanSide::Old, clause);
                let made = node(&read, clause, id, span, DocState::Removed, None);
                assert_eq!(
                    stage_cost(&read, clause, None),
                    node_bytes(&made),
                    "{path:?}"
                );
                let f = made.clause.as_ref().expect("fields");
                deep = deep.max(f.containers.len());
                assert!(heading_bytes(f) > 0 || f.heading_path.is_empty());
            }
        }
        assert_eq!(deep, 5_000);
    }

    /// The largest file of this shape that the side cap lets in: 131,000 quotes
    /// and 43,000 lines, 520,000 bytes. It passes the shipped parse bounds and
    /// has 43,000 blocks, which is over the 20,000 clauses of a side, so the
    /// stage ends with `clause_budget_exceeded` and no node, and the work is
    /// still linear.
    #[test]
    fn the_largest_deep_lazy_file_of_the_side_cap_ends_in_the_clause_budget() {
        use crate::model::clauses::{ClauseStop, clauses_counted};
        use crate::model::markdown::{CONTAINER_ENTRIES, heavy, lazy_definitions, parse_markdown};
        let _heavy = heavy();
        let (d, n) = (131_000, 43_000);
        let text = lazy_definitions(d, n);
        assert_eq!(text.len(), 2 * d + 6 * n);
        assert!(text.len() <= CAP, "{} bytes", text.len());
        {
            let doc = parse_markdown(&text).expect("passes the shipped parse bounds");
            assert_eq!(doc.blocks.len(), n);
            assert_eq!(doc.chains.len(), d);
            let (r, steps) = clauses_counted(&text, &doc);
            assert_eq!(r, Err(ClauseStop::Budget));
            assert!(
                steps <= 8 * text.len() as u64 + 4096,
                "{steps} steps for {} bytes",
                text.len()
            );
        }
        let s = agents_becomes(&text);
        CONTAINER_ENTRIES.with(|c| c.set(0));
        let m = build(&s);
        assert_eq!(counts(&m), (0, 0));
        assert!(
            m.not_analyzed
                .iter()
                .any(|a| a.reason == Reason::ClauseBudgetExceeded),
            "{:?}",
            m.not_analyzed
        );
        assert_eq!(
            CONTAINER_ENTRIES.with(|c| c.get()),
            0,
            "no node was made, so no container was copied"
        );
        crate::check_conservation(s.repo.path(), &m, &Options::default()).expect("conserved");
    }

    // ---- the work counters of the matcher (M3.2) ----------------------------------

    fn with_work<T>(limit: u64, f: impl FnOnce() -> T) -> T {
        MODEL_WORK.with(|c| c.set(limit));
        let out = f();
        MODEL_WORK.with(|c| c.set(MAX_MODEL_WORK));
        out
    }

    /// A model built while the matcher breaks its promise that a score of 1000
    /// and equal texts go together.
    fn built_with_broken_pairs(s: &Scenario) -> Model {
        BREAK_PAIRS.with(|c| c.set(true));
        let m = built_and_conserved(s, "broken pairs");
        BREAK_PAIRS.with(|c| c.set(false));
        m
    }

    /// An edge that `Edge::new_match` refuses is no half pair: the two clauses
    /// are an `added` and a `removed` unit, there is no `clause_matches` edge, and
    /// no clause is `modified`.
    #[test]
    fn a_pair_whose_edge_is_refused_makes_two_ordinary_units_and_no_modified_node() {
        let s = clause_matches();
        let honest = build(&s);
        assert!(stage_edges(&honest) > 0 && has_pairs(&honest));
        let m = built_with_broken_pairs(&s);
        // The pass across files makes its own edges (its score is 1000 and its
        // texts are equal, so it is not refused): they are the only ones left.
        for e in m.edges.iter().filter(|e| e.kind == EdgeKind::ClauseMatches) {
            let matched = e.matched.expect("a match edge has its fields");
            assert_eq!(matched.via, ClauseVia::BlockExact);
            assert_eq!(matched.relation, ClauseRelation::Moved);
        }
        no_half_pairs(&m, "broken pairs");
        let clauses = clause_nodes_of(&m);
        assert!(!clauses.is_empty());
        let ends: std::collections::BTreeSet<&str> = m
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::ClauseMatches)
            .flat_map(|e| [e.from.as_str(), e.to.as_str()])
            .collect();
        assert!(
            clauses.iter().all(|n| match n.state {
                DocState::Modified => ends.contains(n.id.as_str()),
                state => matches!(state, DocState::Added | DocState::Removed),
            }),
            "a clause is added or removed, or modified with its edge"
        );
        assert!(
            clauses.iter().any(|n| n.state != DocState::Modified),
            "the refused pairs are units of their own"
        );
        // Every clause of a pair that a hunk meets is a unit of its own: no
        // clause is lost, and a clause that no hunk meets is no node.
        let honest_clauses = clause_nodes_of(&honest);
        assert!(clauses.len() <= honest_clauses.len());
        assert!(clauses.len() >= honest_clauses.len() / 2);
        for n in &clauses {
            let c = n.clause.as_ref().expect("a clause");
            let meets = m
                .edges
                .iter()
                .any(|e| e.kind == EdgeKind::InClause && e.to == n.id);
            assert!(meets, "{} line {} has no hunk", n.path, c.span.start);
        }
    }

    /// The units of matching work the stage spent on `s`.
    fn work_used(s: &Scenario) -> (Model, u64) {
        WORK_USED.with(|c| c.set(0));
        let m = build(s);
        (m, WORK_USED.with(|c| c.get()))
    }

    /// The files that have `clause_budget_exceeded`, by index.
    fn tripped(m: &Model) -> Vec<usize> {
        let mut v: Vec<usize> = m
            .not_analyzed
            .iter()
            .filter(|n| n.reason == Reason::ClauseBudgetExceeded)
            .map(|n| n.file)
            .collect();
        v.sort_unstable();
        v
    }

    fn clause_ids_of(m: &Model, file: usize) -> Vec<String> {
        let mut v: Vec<String> = m
            .nodes
            .iter()
            .filter(|n| n.clause.as_ref().is_some_and(|c| c.span.file == file))
            .map(|n| n.id.clone())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn the_real_work_limits_are_64_mi_for_a_pair_and_256_mi_for_a_model() {
        use crate::model::clause_match::MAX_FILE_PAIR_WORK;
        assert_eq!((MAX_FILE_PAIR_WORK, MAX_MODEL_WORK), (64 << 20, 256 << 20));
        assert_eq!(model_work().limit, MAX_MODEL_WORK);
        assert_eq!(model_work().used, 0);
    }

    #[test]
    fn the_matching_work_of_the_scenarios_is_counted_and_far_under_the_limit() {
        for (name, s) in [
            ("governance_clauses", governance_clauses()),
            ("clause_matches", clause_matches()),
        ] {
            let (m, used) = work_used(&s);
            assert!(counts(&m).0 > 0, "{name}: a floor, there are nodes");
            // One unit for each file at least, and a small scenario spends little.
            let files = m.files.len() as u64;
            assert!(used >= files, "{name}: {used} units for {files} files");
            assert!(used < 1 << 20, "{name}: {used} units");
        }
    }

    #[test]
    fn a_model_limit_of_zero_gives_every_markdown_file_the_clause_reason_and_no_node() {
        let s = governance_clauses();
        let m = with_work(0, || built_and_conserved(&s, "limit 0"));
        // The five governance Markdown files, the one-sided ones too: a counter
        // that has no room for one unit refuses any file.
        let paths: Vec<&str> = tripped(&m)
            .into_iter()
            .map(|i| {
                m.files[i]
                    .new_path
                    .as_deref()
                    .or(m.files[i].old_path.as_deref())
                    .expect("a path")
            })
            .collect();
        assert_eq!(
            paths,
            [
                "AGENTS.md",
                "docs/adr/0100-example.md",
                "docs/adr/0101-retired.md",
                "docs/adr/0102-added.md",
                "docs/adr/0103-new-name.md",
            ]
        );
        assert_eq!(counts(&m), (0, 0));
        assert_eq!(stage_edges(&m), 0);
        // I6: every file stays, with its plain hunks.
        let base = build(&s);
        assert_eq!(m.files.len(), base.files.len());
        assert_eq!(m.hunks, base.hunks);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    /// The files that trip are the files from some file on, in file order: a
    /// counter that has tripped stays tripped. The files before it are as they
    /// were, and the files from it on have no node and keep their hunks.
    #[test]
    fn a_model_limit_trips_from_one_file_on_and_leaves_the_files_before_it_as_they_were() {
        let s = clause_matches();
        let (full, used) = work_used(&s);
        assert!(tripped(&full).is_empty());
        let files = full.files.len();
        let mut last = files + 1;
        for limit in [0, 1, 20, 100, 400, used / 2, used - 1, used, used + 1] {
            let m = with_work(limit, || built_and_conserved(&s, &format!("limit {limit}")));
            let t = tripped(&m);
            let from = t.first().copied().unwrap_or(files);
            assert_eq!(
                t,
                (from..files).collect::<Vec<_>>(),
                "limit {limit}: a suffix"
            );
            assert!(
                t.len() <= last,
                "limit {limit}: more room, no more files tripped"
            );
            last = t.len();
            for file in 0..files {
                if file < from {
                    assert_eq!(
                        clause_ids_of(&m, file),
                        clause_ids_of(&full, file),
                        "limit {limit}, file {file}"
                    );
                } else {
                    assert!(
                        clause_ids_of(&m, file).is_empty(),
                        "limit {limit}, file {file}"
                    );
                }
            }
            assert_eq!(
                m.hunks, full.hunks,
                "limit {limit}: the hunks are the plain ones"
            );
            assert_eq!(m.files.len(), files);
        }
        // Under the work the model needs, the last file trips. At it, none does.
        let m = with_work(used - 1, || build(&s));
        assert!(!tripped(&m).is_empty());
        let m = with_work(used, || build(&s));
        assert!(tripped(&m).is_empty());
        assert_eq!(m.to_json(), full.to_json());
    }

    /// The hostile scenario ends with counters, not clocks: the work is a number
    /// of units, far under the limit of the model, and the same on every run.
    #[test]
    fn the_hostile_scenario_spends_a_bounded_and_repeatable_number_of_work_units() {
        let s = review_testkit::hostile_clause_matching();
        let (m, used) = work_used(&s);
        let again = work_used(&s).1;
        assert_eq!(used, again, "the counter is a function of the input");
        eprintln!("WORK hostile_clause_matching used={used}");
        // About 22,000 clauses on a side across the files that are matched: the
        // spike found 150,000 units as the real maximum, and the limit is 256 Mi.
        assert!(used > 100_000, "a floor: {used}");
        assert!(used < MAX_MODEL_WORK / 8, "{used} of {MAX_MODEL_WORK}");
        let (_, small) = work_used(&clause_matches());
        eprintln!("WORK clause_matches used={small}");
        assert!(small < used);
        // The only file with the clause reason is the one that is over the clause
        // cap of the Markdown stage: no file trips the work limit.
        let over = m
            .files
            .iter()
            .position(|f| f.new_path.as_deref() == Some("docs/adr/0405-over-the-cap.md"))
            .expect("the file is listed");
        assert_eq!(tripped(&m), [over]);
        assert!(!has(&m, "clause_nodes") && !has(&m, "clause_edges") && !has(&m, "clause_bytes"));
    }

    // ---- the exact pass across files ---------------------------------------------

    fn loose(kind: BlockKind, digest: &str, file: usize, side: SpanSide) -> Loose<'_> {
        Loose {
            kind,
            digest,
            file,
            side,
        }
    }

    #[test]
    fn a_removed_and_an_added_clause_of_equal_kind_and_digest_in_two_files_are_a_pair() {
        use SpanSide::{New, Old};
        let l = [
            loose(BlockKind::Paragraph, "aa", 0, Old),
            loose(BlockKind::Paragraph, "aa", 1, New),
        ];
        assert_eq!(cross_pairs(&l), [(0, 1)]);
        // The head clause may come first in the list.
        let l = [
            loose(BlockKind::Paragraph, "aa", 1, New),
            loose(BlockKind::Paragraph, "aa", 0, Old),
        ];
        assert_eq!(cross_pairs(&l), [(1, 0)]);
    }

    #[test]
    fn the_pass_needs_the_same_kind_the_same_digest_and_two_files() {
        use SpanSide::{New, Old};
        for (what, l) in [
            (
                "another kind",
                [
                    loose(BlockKind::Paragraph, "aa", 0, Old),
                    loose(BlockKind::Heading, "aa", 1, New),
                ],
            ),
            (
                "another digest",
                [
                    loose(BlockKind::Paragraph, "aa", 0, Old),
                    loose(BlockKind::Paragraph, "ab", 1, New),
                ],
            ),
            (
                "one file",
                [
                    loose(BlockKind::Paragraph, "aa", 3, Old),
                    loose(BlockKind::Paragraph, "aa", 3, New),
                ],
            ),
            (
                "two removed",
                [
                    loose(BlockKind::Paragraph, "aa", 0, Old),
                    loose(BlockKind::Paragraph, "aa", 1, Old),
                ],
            ),
            (
                "two added",
                [
                    loose(BlockKind::Paragraph, "aa", 0, New),
                    loose(BlockKind::Paragraph, "aa", 1, New),
                ],
            ),
        ] {
            assert!(cross_pairs(&l).is_empty(), "{what}");
        }
        // The control: the same list with the fault mended pairs.
        let l = [
            loose(BlockKind::Paragraph, "aa", 0, Old),
            loose(BlockKind::Paragraph, "aa", 1, New),
        ];
        assert_eq!(cross_pairs(&l).len(), 1);
    }

    #[test]
    fn a_digest_that_is_not_unique_on_either_side_pairs_nothing_even_with_a_unique_twin() {
        use SpanSide::{New, Old};
        // Two removed and one added of one text: no pair. A second text that is
        // unique on both sides pairs.
        let l = [
            loose(BlockKind::Paragraph, "aa", 0, Old),
            loose(BlockKind::Paragraph, "aa", 1, Old),
            loose(BlockKind::Paragraph, "aa", 2, New),
            loose(BlockKind::Paragraph, "bb", 0, Old),
            loose(BlockKind::Paragraph, "bb", 2, New),
        ];
        assert_eq!(cross_pairs(&l), [(3, 4)]);
    }

    #[test]
    fn the_pairs_come_in_the_order_of_kind_and_digest_whatever_the_order_of_the_list() {
        use SpanSide::{New, Old};
        let texts = ["cc", "aa", "bb"];
        let list = |order: &[usize]| -> Vec<(BlockKind, &str, usize, SpanSide)> {
            order
                .iter()
                .flat_map(|&i| {
                    [
                        (BlockKind::Paragraph, texts[i], i, Old),
                        (BlockKind::Paragraph, texts[i], i + 10, New),
                    ]
                })
                .collect()
        };
        let digests = |order: &[usize]| -> Vec<String> {
            let l = list(order);
            let loose: Vec<Loose<'_>> = l
                .iter()
                .map(|&(kind, digest, file, side)| Loose {
                    kind,
                    digest,
                    file,
                    side,
                })
                .collect();
            cross_pairs(&loose)
                .into_iter()
                .map(|(b, _)| loose[b].digest.to_owned())
                .collect()
        };
        assert_eq!(digests(&[0, 1, 2]), ["aa", "bb", "cc"]);
        assert_eq!(digests(&[2, 1, 0]), ["aa", "bb", "cc"]);
        assert_eq!(digests(&[1, 0, 2]), ["aa", "bb", "cc"]);
    }

    #[test]
    fn two_builds_of_one_scenario_are_the_same_bytes() {
        let s = governance_clauses();
        assert_eq!(build(&s).to_json(), build(&s).to_json());
    }

    // ---- wording (M3.3, Task 57) -------------------------------------------------

    use crate::model::graph::{Modal, WordingClass, WordingRule, WordingSignal};
    use review_testkit::{HOSTILE_WORDING_CLAUSES, hostile_wording};

    /// `AGENTS.md` that changes from `base` to `head`.
    fn agents_changes(base: &str, head: &str) -> Scenario {
        let mut repo = RepoBuilder::new();
        repo.write("AGENTS.md", base.as_bytes());
        let b = repo.commit("base");
        repo.write("AGENTS.md", head.as_bytes());
        let h = repo.commit("head");
        Scenario {
            repo,
            base: b,
            head: h,
        }
    }

    /// The wording of the clause nodes of a model that are on `side`, in order of
    /// their first byte.
    fn wording_on(m: &Model, side: SpanSide) -> Vec<(&ClauseFields, Option<&Wording>)> {
        let mut v: Vec<_> = m
            .nodes
            .iter()
            .filter_map(|n| n.clause.as_ref())
            .filter(|f| f.side == side)
            .map(|f| (f, f.wording.as_ref()))
            .collect();
        v.sort_by_key(|(f, _)| f.byte_start);
        v
    }

    fn modal_word(i: usize) -> Modal {
        Modal {
            start: i,
            len: 4,
            entry: "lc.must".to_owned(),
            confidence_milli: 600,
        }
    }

    fn signal(i: usize) -> WordingSignal {
        WordingSignal {
            rule: WordingRule::ScopeCondition,
            side: SpanSide::New,
            start: i,
            len: 2,
        }
    }

    fn wording_of_counts(modals: usize, signals: usize) -> Wording {
        Wording {
            classes: Vec::new(),
            rules: Vec::new(),
            confidence_milli: None,
            modals: (0..modals).map(modal_word).collect(),
            modals_cut: None,
            signals: (0..signals).map(signal).collect(),
        }
    }

    /// `UpMax` as `up_max`.
    fn snake(name: &str) -> String {
        let mut out = String::new();
        for (i, c) in name.chars().enumerate() {
            if c.is_ascii_uppercase() && i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        }
        out
    }

    /// Each class and rule of the rules module has the model value of the same
    /// name and rank, so the lists of the model and of the rules cannot drift.
    #[test]
    fn each_class_and_rule_maps_to_the_model_value_of_its_name_and_rank() {
        use crate::model::wording::{Class, Rule};
        let classes = [
            Class::Added,
            Class::Removed,
            Class::Strengthened,
            Class::Weakened,
            Class::Rescoped,
            Class::Reversed,
        ];
        assert_eq!(classes.len(), WordingClass::ALL.len());
        for c in classes {
            let w = WordingClass::from(c);
            assert_eq!(w.rank(), c.rank(), "{c:?}");
            assert_eq!(
                serde_json::to_value(w).expect("json"),
                snake(&format!("{c:?}"))
            );
            assert_eq!(WordingClass::ALL[usize::from(c.rank())], w);
        }
        let rules = [
            Rule::Add,
            Rule::Remove,
            Rule::Up,
            Rule::Down,
            Rule::UpMax,
            Rule::DownMax,
            Rule::AddModal,
            Rule::RemoveModal,
            Rule::Flip,
            Rule::ScopeCondition,
            Rule::ScopeQuantifier,
            Rule::ScopeReference,
        ];
        assert_eq!(rules.len(), WordingRule::ALL.len());
        for r in rules {
            let w = WordingRule::from(r);
            assert_eq!(w.rank(), r.rank(), "{r:?}");
            assert_eq!(
                serde_json::to_value(w).expect("json"),
                snake(&format!("{r:?}"))
            );
            assert_eq!(WordingRule::ALL[usize::from(r.rank())], w);
            // The class of a rule is the model class the model rule gives.
            assert_eq!(WordingClass::from(r.class()).rank(), r.class().rank());
        }
    }

    #[test]
    fn the_wording_of_a_node_costs_64_and_160_for_each_modal_and_each_signal() {
        assert_eq!(wording_bytes(None), 0);
        for (m, s) in [(0, 0), (1, 0), (0, 1), (3, 2), (16, 16)] {
            let w = wording_of_counts(m, s);
            assert_eq!(wording_bytes(Some(&w)), 64 + 160 * (m + s), "{m} {s}");
        }
        // The classes, the rules and the two optional fields are in the 64.
        let mut w = wording_of_counts(1, 0);
        w.classes = vec![WordingClass::Added, WordingClass::Reversed];
        w.rules = vec![WordingRule::Add, WordingRule::Flip];
        w.confidence_milli = Some(600);
        w.modals_cut = Some(true);
        assert_eq!(wording_bytes(Some(&w)), 64 + 160);
    }

    /// The estimate is an upper bound of what the field writes: 160 bytes cover a
    /// modal with the longest entry id and six-digit offsets, a signal likewise.
    #[test]
    fn the_estimate_of_a_wording_is_not_under_the_json_it_writes() {
        let mut w = wording_of_counts(16, 16);
        w.classes = WordingClass::ALL.to_vec();
        w.rules = WordingRule::ALL.to_vec();
        w.confidence_milli = Some(1000);
        w.modals_cut = Some(true);
        for m in &mut w.modals {
            m.start = 524_288;
            m.len = 15;
            m.entry = "caps.not_recommended".to_owned();
        }
        for x in &mut w.signals {
            x.start = 524_288;
            x.len = 524_288;
            x.rule = WordingRule::ScopeQuantifier;
        }
        let json = serde_json::to_string(&w).expect("json");
        assert!(wording_bytes(Some(&w)) >= json.len(), "{}", json.len());
    }

    /// `stage_cost` of a clause with its wording is `node_bytes` of the node made
    /// with it, for clauses under headings and a path that escapes, and the
    /// wording is what the two differ by.
    #[test]
    fn the_cost_the_stage_charges_for_a_clause_with_wording_is_the_node_bytes_of_its_node() {
        let text = "# Title \"q\"\n\n## Sub\n\nTeams must tag.\n\n> Teams should note.\n";
        for path in [&b"docs/adr/0001-a.md"[..], b"docs/a\\b\"c.md"] {
            let read = read_side(SpanSide::New, path, text.as_bytes(), &[], 0)
                .unwrap_or_else(|_| panic!("reads"));
            for (i, clause) in read.clauses.items.iter().enumerate() {
                let span = Span {
                    file: 0,
                    side: SpanSide::New,
                    start: 0,
                    len: 1,
                };
                let id = clause_id(path, SpanSide::New, clause);
                let w = wording_of_counts(i % 4, i % 3);
                let plain = node(&read, clause, id.clone(), span, DocState::Added, None);
                let made = node(&read, clause, id, span, DocState::Added, Some(w.clone()));
                assert_eq!(
                    node_bytes(&made),
                    node_bytes(&plain) + wording_bytes(Some(&w))
                );
                assert_eq!(stage_cost(&read, clause, Some(&w)), node_bytes(&made));
                assert_eq!(stage_cost(&read, clause, None), node_bytes(&plain));
                assert_eq!(wording_bytes(Some(&w)), 64 + 160 * (i % 4 + i % 3));
            }
        }
    }

    /// `n` rules of one modal word each, as paragraphs, under a heading.
    fn must_paragraphs(n: usize) -> String {
        let mut s = String::from("# Rules\n\n");
        for i in 0..n {
            s.push_str(&format!("Rule {i} must hold.\n\n"));
        }
        s
    }

    /// A modal-heavy file is charged for its wording and stops at a lowered cap:
    /// the cap that fits the nodes without their wording is too small.
    #[test]
    fn a_file_of_modal_clauses_stops_at_a_lowered_byte_cap_with_clause_bytes() {
        let s = agents_becomes(&must_paragraphs(10));
        let full = build(&s);
        let total = byte_total(&full);
        let nodes = counts(&full).0;
        assert_eq!(nodes, 10);
        let with_wording = full
            .nodes
            .iter()
            .filter_map(|n| n.clause.as_ref().and_then(|f| f.wording.as_ref()))
            .count();
        assert_eq!(with_wording, 10, "each rule has a modal word");
        // 64 for the field and 160 for the one modal, on each of the ten nodes.
        let without = total - 10 * 224;
        let at_without = with_byte_cap(without, || build(&s));
        assert!(has(&at_without, "clause_bytes"));
        assert!(counts(&at_without).0 < nodes);
        let at_total = with_byte_cap(total, || build(&s));
        assert!(!has(&at_total, "clause_bytes"));
        assert_eq!(at_total.to_json(), full.to_json());
        let under = with_byte_cap(total - 1, || build(&s));
        assert!(has(&under, "clause_bytes"));
        assert_eq!(counts(&under).0, nodes - 1);
        assert!(byte_total(&under) < total);
    }

    /// The whole of `hostile_wording`, at the real budget: the stage stops in the
    /// long-named file, the nodes it made fit the 8 MiB and one more would not,
    /// and without the wording all of them would have fitted.
    #[test]
    fn the_wording_of_16000_clauses_passes_the_real_byte_budget() {
        let s = hostile_wording();
        let m = build(&s);
        assert_eq!(m.graph.incomplete, ["clause_bytes"]);
        crate::check_conservation(s.repo.path(), &m, &Options::default()).expect("conserved");
        let total = byte_total(&m);
        let last = m
            .nodes
            .iter()
            .rfind(|n| n.kind == NodeKind::Clause && n.path.contains("0603-many"))
            .expect("a node of the long-named file");
        let each = node_bytes(last);
        assert!(
            total <= MAX_CLAUSE_BYTES && total + each > MAX_CLAUSE_BYTES,
            "{total} + {each}"
        );
        assert!(
            HOSTILE_WORDING_CLAUSES * (each - 224) < MAX_CLAUSE_BYTES,
            "the clauses of one modal word would all fit without the wording"
        );
    }

    #[test]
    fn at_most_16_modals_are_kept_and_modals_cut_says_when_more_were_found() {
        for (n, cut) in [
            (1, None),
            (15, None),
            (16, None),
            (17, Some(true)),
            (40, Some(true)),
        ] {
            let head = format!("# Rules\n\n{}\n", "should ".repeat(n));
            let m = build(&agents_changes("# Rules\n", &head));
            let nodes = wording_on(&m, SpanSide::New);
            assert_eq!(nodes.len(), 1, "{n}");
            let (f, w) = nodes[0];
            let w = w.unwrap_or_else(|| panic!("no wording for {n} modals"));
            assert_eq!(w.modals.len(), n.min(16), "{n}");
            assert_eq!(w.modals_cut, cut, "{n}");
            // The words are in byte order from the start of the clause.
            for (i, x) in w.modals.iter().enumerate() {
                assert_eq!((x.start, x.len), (f.byte_start + 7 * i, 6), "{n} {i}");
                assert_eq!(x.entry, "ext.should");
            }
            assert_eq!(w.classes, [WordingClass::Added], "{n}");
        }
    }

    /// The classes of a pair read all the modals, not the 16 that are kept: the
    /// 17th word of the head is `must` where the base has `should`.
    #[test]
    fn the_classes_use_every_modal_found_and_not_the_16_kept() {
        let base = format!("# Rules\n\n{}\n", "should ".repeat(17));
        let head = format!("# Rules\n\n{}must\n", "should ".repeat(16));
        let m = build(&agents_changes(&base, &head));
        let (b, h) = (wording_on(&m, SpanSide::Old), wording_on(&m, SpanSide::New));
        assert_eq!((b.len(), h.len()), (1, 1));
        let (bw, hw) = (b[0].1.expect("base wording"), h[0].1.expect("head wording"));
        assert_eq!(hw.classes, [WordingClass::Strengthened]);
        assert_eq!(hw.rules, [WordingRule::Up]);
        assert_eq!(hw.confidence_milli, Some(500));
        assert_eq!((hw.modals.len(), hw.modals_cut), (16, Some(true)));
        assert!(hw.modals.iter().all(|x| x.entry == "ext.should"));
        // The base node has its 16 and the cut, and no class.
        assert_eq!((bw.modals.len(), bw.modals_cut), (16, Some(true)));
        assert!(bw.classes.is_empty() && bw.rules.is_empty());
        assert!(bw.confidence_milli.is_none() && bw.signals.is_empty());
    }

    /// Heading, paragraph and table row are read. The other four kinds have a
    /// modal word in their text, and no wording.
    #[test]
    fn only_a_heading_a_paragraph_and_a_table_row_are_scanned() {
        let head = "\
---
note: teams must plan
---

# Teams must plan

Teams must plan.

| Role must | Duty |
| --- | --- |
| Owner | must plan |

    teams must plan

```text
teams must plan
```

<div>
teams must plan
</div>

[ref]: /plan \"teams must plan\"
";
        let m = build(&agents_changes("# Rules\n", head));
        let mut seen = Vec::new();
        for (f, w) in wording_on(&m, SpanSide::New) {
            let read = matches!(
                f.block_kind,
                BlockKind::Heading | BlockKind::Paragraph | BlockKind::TableRow
            );
            assert_eq!(w.is_some(), read, "{:?}: {w:?}", f.block_kind);
            seen.push(f.block_kind);
        }
        seen.sort();
        seen.dedup();
        assert_eq!(seen, BlockKind::ALL, "every kind is in the file");
    }

    /// A clause with no partner: `added` on the head side, `removed` on the base
    /// side, with the confidence of its words. A clause with no modal word has
    /// no wording.
    #[test]
    fn a_clause_with_no_partner_is_added_or_removed_by_its_side() {
        let base = "# Rules\n\nStewards shall file the minutes.\n\nNotes live in the tracker.\n";
        let head = "# Rules\n\nOwners MUST archive each note.\n\nNotes live in the tracker.\n";
        let m = build(&agents_changes(base, head));
        let (b, h) = (wording_on(&m, SpanSide::Old), wording_on(&m, SpanSide::New));
        let (bw, hw) = (b[0].1.expect("base"), h[0].1.expect("head"));
        assert_eq!(
            (bw.classes.clone(), bw.rules.clone()),
            (vec![WordingClass::Removed], vec![WordingRule::Remove])
        );
        assert_eq!(bw.confidence_milli, Some(900));
        assert_eq!(
            (hw.classes.clone(), hw.rules.clone()),
            (vec![WordingClass::Added], vec![WordingRule::Add])
        );
        assert_eq!(hw.confidence_milli, Some(1000));
        // Neither node is paired.
        assert!(!m.edges.iter().any(|e| e.kind == EdgeKind::ClauseMatches));
        // A clause with no modal word has none.
        let m = build(&agents_changes(
            "# Rules\n",
            "# Rules\n\nNotes live in the tracker.\n",
        ));
        assert!(wording_on(&m, SpanSide::New)[0].1.is_none());
    }

    /// A head clause that loses its modal word, or gains one, has a class and a
    /// wording whether or not it has a modal word of its own.
    #[test]
    fn a_head_clause_that_has_a_class_has_wording_without_a_modal_of_its_own() {
        let m = build(&agents_changes(
            "# Rules\n\nTeams must tag every release.\n",
            "# Rules\n\nTeams tag every release.\n",
        ));
        let (b, h) = (wording_on(&m, SpanSide::Old), wording_on(&m, SpanSide::New));
        let (bw, hw) = (b[0].1.expect("base"), h[0].1.expect("head"));
        assert_eq!(bw.modals.len(), 1);
        assert!(bw.classes.is_empty());
        assert!(hw.modals.is_empty());
        assert_eq!(hw.classes, [WordingClass::Removed]);
        assert_eq!(hw.rules, [WordingRule::Remove]);
        assert_eq!(hw.confidence_milli, Some(600));
        let m = build(&agents_changes(
            "# Rules\n\nTeams tag every release.\n",
            "# Rules\n\nTeams must tag every release.\n",
        ));
        let (b, h) = (wording_on(&m, SpanSide::Old), wording_on(&m, SpanSide::New));
        assert!(b[0].1.is_none(), "no modal and no class on the base node");
        let hw = h[0].1.expect("head");
        assert_eq!(
            (hw.modals.len(), hw.classes.clone()),
            (1, vec![WordingClass::Added])
        );
        assert_eq!(hw.rules, [WordingRule::Add]);
    }

    /// The digest of a clause makes each run of Unicode white space one space,
    /// and the lexicon joins the two words of `must not` over ASCII bytes only. So
    /// two clauses of equal digest can read differently: `must\u{a0}not` is a
    /// plain `must`. The pair is judged by what the lexicon reads, not by the digest.
    #[test]
    fn a_pair_of_equal_digests_whose_modals_read_differently_is_judged() {
        for (gap, what) in [
            ("\u{a0}", "no-break space"),
            ("\u{2003}", "em space"),
            ("    ", "four spaces"),
            (" \u{a0} ", "a space, a no-break space and a space"),
        ] {
            let base = "# Rules\n\nTeams must not tag the release.\n".to_owned();
            let head = format!("# Rules\n\nTeams must{gap}not tag the release.\n");
            // Both orders: the gap on the head side and on the base side.
            for (b, h, class, rule) in [
                (&base, &head, WordingClass::Reversed, WordingRule::Flip),
                (&head, &base, WordingClass::Reversed, WordingRule::Flip),
            ] {
                let m = build(&agents_changes(b, h));
                let edge = m.edges.iter().find(|e| e.kind == EdgeKind::ClauseMatches);
                let edge = edge.unwrap_or_else(|| panic!("{what}: no pair"));
                assert!(
                    edge.matched.expect("matched").text_equal,
                    "{what}: equal digests"
                );
                let (bw, hw) = (
                    wording_on(&m, SpanSide::Old)[0].1.expect("base"),
                    wording_on(&m, SpanSide::New)[0].1.expect("head"),
                );
                assert_eq!(hw.classes, [class], "{what}");
                assert_eq!(hw.rules, [rule], "{what}");
                assert!(bw.classes.is_empty() && bw.rules.is_empty(), "{what}");
            }
        }
    }

    /// A pair of equal digests whose count of modals differs: `do\u{a0}not` is not
    /// a modal word, so the head has lost its one.
    #[test]
    fn a_pair_of_equal_digests_that_loses_a_modal_to_a_gap_is_removed() {
        let m = build(&agents_changes(
            "# Rules\n\nTeams do not tag the release.\n",
            "# Rules\n\nTeams do\u{a0}not tag the release.\n",
        ));
        let hw = wording_on(&m, SpanSide::New)[0].1.expect("head wording");
        assert!(hw.modals.is_empty());
        assert_eq!(hw.classes, [WordingClass::Removed]);
        assert_eq!(hw.rules, [WordingRule::Remove]);
        assert_eq!(hw.confidence_milli, Some(800));
    }

    /// The pass across files clears the signals too, and a cut that was set stays.
    #[test]
    fn the_exact_pass_across_files_clears_the_signals_of_both_nodes() {
        let mut out = ClauseGraph::default();
        for (file, side, state) in [
            (0, SpanSide::Old, DocState::Removed),
            (1, SpanSide::New, DocState::Added),
        ] {
            let mut w = alone(
                WordingClass::Rescoped,
                WordingRule::ScopeCondition,
                Some(true),
            );
            w.signals = vec![signal(5)];
            out.nodes.push(loose_node(file, side, state, Some(w)));
        }
        pair_across_files(&mut out, 10);
        for n in &out.nodes {
            let w = n
                .clause
                .as_ref()
                .and_then(|f| f.wording.as_ref())
                .expect("wording");
            assert!(w.signals.is_empty() && w.classes.is_empty() && w.rules.is_empty());
            assert_eq!((w.modals.len(), w.modals_cut), (1, Some(true)));
        }
    }

    /// Texts that differ in white space only, and whose modals read the same, have
    /// no class, with a Unicode space, a longer gap or a break in the line.
    #[test]
    fn a_pair_that_differs_in_white_space_only_and_reads_the_same_has_no_class() {
        for gap in ["\u{a0}", "\u{2003}", "  ", "\n", "\t"] {
            let base = "# Rules\n\nTeams must tag the release.\n";
            let head = format!("# Rules\n\nTeams must{gap}tag the release.\n");
            let m = build(&agents_changes(base, &head));
            for side in [SpanSide::Old, SpanSide::New] {
                let w = wording_on(&m, side)[0].1.expect("modal words");
                assert_eq!(w.modals.len(), 1, "{gap:?}");
                assert!(w.classes.is_empty() && w.rules.is_empty(), "{gap:?}");
                assert!(
                    w.confidence_milli.is_none() && w.signals.is_empty(),
                    "{gap:?}"
                );
            }
        }
    }

    /// A re-wrap inside a code span changes the span's text but not the digest of
    /// the clause. The pair has equal digests, so it has no class, though the rules
    /// would read the two spans as different.
    #[test]
    fn a_re_wrap_inside_a_code_span_gives_no_class() {
        let m = build(&agents_changes(
            "# Rules\n\nRun `foo\nbar` which must pass.\n",
            "# Rules\n\nRun `foo bar` which must pass.\n",
        ));
        for side in [SpanSide::Old, SpanSide::New] {
            let w = wording_on(&m, side)[0].1.expect("modal words");
            assert_eq!(w.modals.len(), 1);
            assert!(w.classes.is_empty() && w.rules.is_empty() && w.signals.is_empty());
        }
    }

    /// The offsets of a signal are in the file of its own side: the base clause
    /// and the head clause start at different bytes here.
    #[test]
    fn a_signal_is_at_the_offset_of_its_own_side() {
        let base = "# Rules\n\nAn intro line.\n\nEvery service must keep a log.\n";
        let head = "# Rules\n\nEach service must keep a log.\n";
        let m = build(&agents_changes(base, head));
        let hw = wording_on(&m, SpanSide::New)[0].1.expect("head wording");
        assert_eq!(hw.classes, [WordingClass::Rescoped]);
        let (every, each) = (
            base.find("Every").expect("every"),
            head.find("Each").expect("each"),
        );
        assert_ne!(every, each);
        let got: Vec<_> = hw
            .signals
            .iter()
            .map(|x| (x.rule, x.side, x.start, x.len))
            .collect();
        assert_eq!(
            got,
            [
                (WordingRule::ScopeQuantifier, SpanSide::Old, every, 5),
                (WordingRule::ScopeQuantifier, SpanSide::New, each, 4),
            ]
        );
    }

    /// A pair of clauses with equal digests has no class, and each node keeps its
    /// modal words.
    #[test]
    fn a_pair_of_equal_digests_has_modals_on_both_nodes_and_no_class() {
        let m = build(&agents_changes(
            "# Rules\n\nTeams must tag\nevery release.\n",
            "# Rules\n\nTeams must tag every\nrelease.\n",
        ));
        for side in [SpanSide::Old, SpanSide::New] {
            let nodes = wording_on(&m, side);
            assert_eq!(nodes.len(), 1);
            let w = nodes[0].1.expect("wording");
            assert_eq!(w.modals.len(), 1);
            assert!(w.classes.is_empty() && w.rules.is_empty());
            assert!(w.confidence_milli.is_none() && w.signals.is_empty());
        }
    }

    /// A clause node as the exact pass across files sees it: a paragraph of the
    /// given file, side and digest, with the wording it was made with.
    fn loose_node(file: usize, side: SpanSide, state: DocState, w: Option<Wording>) -> Node {
        Node {
            kind: NodeKind::Clause,
            id: format!("{file}{side:?}"),
            path: format!("f{file}.md"),
            path_bytes_hex: String::new(),
            state,
            symbol: None,
            clause: Some(ClauseFields {
                side,
                block_kind: BlockKind::Paragraph,
                containers: Vec::new(),
                heading_path: Vec::new(),
                heading_path_hex: Vec::new(),
                heading_cut: None,
                text_digest: "d".repeat(64),
                span: Span {
                    file,
                    side,
                    start: 0,
                    len: 1,
                },
                byte_start: 0,
                byte_len: 10,
                wording: w,
            }),
        }
    }

    fn alone(class: WordingClass, rule: WordingRule, cut: Option<bool>) -> Wording {
        Wording {
            classes: vec![class],
            rules: vec![rule],
            confidence_milli: Some(600),
            modals: vec![modal_word(3)],
            modals_cut: cut,
            signals: Vec::new(),
        }
    }

    /// The exact pass across files pairs nodes that were made `removed` and
    /// `added`, with a class each. A pair of equal digests has none, so the pass
    /// clears the classes, the rules and the confidence of both nodes and keeps
    /// their modals. This is the case that a stage which reads the pair when it
    /// makes the nodes never sees.
    #[test]
    fn the_exact_pass_across_files_clears_the_classes_and_keeps_the_modals() {
        let mut out = ClauseGraph::default();
        out.nodes.push(loose_node(
            0,
            SpanSide::Old,
            DocState::Removed,
            Some(alone(
                WordingClass::Removed,
                WordingRule::Remove,
                Some(true),
            )),
        ));
        out.nodes.push(loose_node(
            1,
            SpanSide::New,
            DocState::Added,
            Some(alone(WordingClass::Added, WordingRule::Add, None)),
        ));
        let before: Vec<usize> = out.nodes.iter().map(node_bytes).collect();
        pair_across_files(&mut out, 10);
        assert_eq!(out.edges.len(), 1);
        for n in &out.nodes {
            assert_eq!(n.state, DocState::Modified);
        }
        let w0 = out.nodes[0]
            .clause
            .as_ref()
            .and_then(|f| f.wording.as_ref());
        let w1 = out.nodes[1]
            .clause
            .as_ref()
            .and_then(|f| f.wording.as_ref());
        let cleared = |cut| Wording {
            classes: Vec::new(),
            rules: Vec::new(),
            confidence_milli: None,
            modals: vec![modal_word(3)],
            modals_cut: cut,
            signals: Vec::new(),
        };
        assert_eq!(w0, Some(&cleared(Some(true))));
        assert_eq!(w1, Some(&cleared(None)));
        // What the stage charged for the two nodes is what they hold now.
        let after: Vec<usize> = out.nodes.iter().map(node_bytes).collect();
        assert_eq!(before, after);
    }

    /// A node that was paired across files and has no modal word keeps no wording.
    #[test]
    fn the_exact_pass_across_files_leaves_no_wording_without_a_modal() {
        let mut out = ClauseGraph::default();
        let mut classes_only = alone(WordingClass::Removed, WordingRule::Remove, None);
        classes_only.modals.clear();
        out.nodes.push(loose_node(
            0,
            SpanSide::Old,
            DocState::Removed,
            Some(classes_only),
        ));
        out.nodes
            .push(loose_node(1, SpanSide::New, DocState::Added, None));
        pair_across_files(&mut out, 10);
        assert_eq!(out.edges.len(), 1);
        for n in &out.nodes {
            assert!(n.clause.as_ref().expect("fields").wording.is_none());
        }
    }

    /// The steps the stage takes to read wording while it builds `s`.
    fn wording_steps_of(s: &Scenario) -> (Model, u64) {
        WORDING_STEPS.with(|c| c.set(0));
        let m = build(s);
        (m, WORDING_STEPS.with(|c| c.get()))
    }

    /// The work of reading wording is linear in the text of the nodes: twice the
    /// clauses take about twice the steps, and a step count is at most 40 for
    /// each byte of text, as the lexicon's bound says.
    #[test]
    fn the_wording_work_of_the_stage_is_linear_in_the_text_of_the_nodes() {
        let mut steps = Vec::new();
        for n in [1_000, 2_000, 4_000] {
            let text = must_paragraphs(n);
            let (m, k) = wording_steps_of(&agents_becomes(&text));
            assert_eq!(counts(&m).0, n);
            assert!(k > 0, "no steps were counted");
            assert!(
                k <= 40 * text.len() as u64,
                "{k} steps for {} bytes",
                text.len()
            );
            steps.push(k);
        }
        // Twice the text, at most 2.2 times the steps.
        assert!(steps[1] * 10 <= steps[0] * 22, "{steps:?}");
        assert!(steps[2] * 10 <= steps[1] * 22, "{steps:?}");
    }

    /// A pair is read once: the steps of a model of pairs are linear too, and a
    /// pair whose texts are equal reads no further than the scan.
    #[test]
    fn the_wording_work_of_pairs_is_linear_in_the_text_of_the_nodes() {
        let (mut steps, mut sizes) = (Vec::new(), Vec::new());
        for n in [1_000, 2_000] {
            let base = must_paragraphs(n);
            let head = base.replace(" must ", " should ");
            let (m, k) = wording_steps_of(&agents_changes(&base, &head));
            assert_eq!(counts(&m).0, 2 * n);
            assert!(k > 0);
            steps.push(k);
            sizes.push((base.len() + head.len()) as u64);
        }
        assert!(
            steps.iter().zip(&sizes).all(|(k, len)| *k <= 40 * len),
            "{steps:?} {sizes:?}"
        );
        assert!(steps[1] * 10 <= steps[0] * 22, "{steps:?}");
    }

    /// The hostile clause of 100,000 modal words: the scan is linear.
    #[test]
    fn a_clause_of_100000_modals_costs_a_number_of_steps_in_its_length() {
        let text = format!("# Rules\n\n{}\n", "must ".repeat(100_000));
        let (m, k) = wording_steps_of(&agents_becomes(&text));
        assert_eq!(counts(&m).0, 1);
        assert!(
            k > 0 && k <= 40 * text.len() as u64,
            "{k} steps for {}",
            text.len()
        );
    }

    /// The gap of a two-word form after a line break is a run of any length (its
    /// prefix), and each byte of it is a step: 16 forms with a gap each cost their
    /// bytes, and twice the gap is about twice the steps (M3.3 review F1, F2).
    #[test]
    fn modals_followed_by_long_gaps_cost_steps_in_the_bytes_of_the_gaps() {
        let mut steps = Vec::new();
        for gap in [5_000usize, 10_000, 20_000] {
            let one = format!("must\n{}not. ", " \t".repeat(gap / 2));
            let text = format!("# Rules\n\n{}\n", one.repeat(16));
            let (m, k) = wording_steps_of(&agents_becomes(&text));
            assert_eq!(counts(&m).0, 1);
            assert!(
                16 * gap as u64 <= k && k <= 40 * text.len() as u64,
                "{k} steps for 16 gaps of {gap} in {} bytes",
                text.len()
            );
            steps.push(k);
        }
        assert!(steps[1] * 10 <= steps[0] * 22, "{steps:?}");
        assert!(steps[2] * 10 <= steps[1] * 22, "{steps:?}");
    }

    /// One form whose prefix after the line break is 256 KiB of spaces and tabs:
    /// the scan reads it once.
    #[test]
    fn a_gap_of_256_kib_is_read_once() {
        let n = 256 * 1024;
        let text = format!("# Rules\n\nmust\n{}not.\n", " \t".repeat(n / 2));
        let (_, k) = wording_steps_of(&agents_becomes(&text));
        assert!(
            n as u64 <= k && k <= 40 * text.len() as u64,
            "{k} steps for {} bytes",
            text.len()
        );
    }

    /// A pair of 5,000 code spans each reads at most 16 spans of each side, so
    /// the work stays a small multiple of the text.
    #[test]
    fn a_pair_of_5000_code_spans_costs_a_number_of_steps_in_its_length() {
        let spans = |head: bool| {
            let mut s = String::from("# Rules\n\n");
            for i in 0..5_000 {
                let c = if head && i % 10 == 0 { 'h' } else { 's' };
                s.push_str(&format!("`{c}{i:04}` "));
            }
            s.push_str("must hold.\n");
            s
        };
        let (base, head) = (spans(false), spans(true));
        let (m, k) = wording_steps_of(&agents_changes(&base, &head));
        assert_eq!(counts(&m).0, 2);
        let len = (base.len() + head.len()) as u64;
        assert!(k > 0 && k <= 100 * len, "{k} steps for {len} bytes");
    }
}
