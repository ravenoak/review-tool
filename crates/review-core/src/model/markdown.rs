//! Markdown blocks with byte ranges (M3.1, Task 48; spike A).
//!
//! `parse_markdown` parses one side of a governance file with comrak and lists
//! its leaf blocks in document order: headings, paragraphs, table rows (the
//! delimiter row too), code blocks, HTML blocks, link definitions and front
//! matter. Each block is a byte range into the input, with the containers around
//! it (list item, block quote, footnote definition) and the byte ranges of the
//! headings above it. Nothing here copies text. Task 49 cuts clauses and
//! sentences from the ranges.
//!
//! * **Containers are stored once.** A block holds a `Chain`, four bytes that
//!   name a node of the arena `MdDoc::chains`. The walk makes one node for each
//!   container it sees open, which points to the container around it and keeps
//!   its depth, its number of block quotes and the JSON bytes of the names of the
//!   whole chain. The numbers are read in O(1) (`depth`, `quotes`, `json_bytes`),
//!   and `containers` writes the names out, outermost first, for the one place
//!   that makes a node. So a lazy continuation line under D quotes costs one
//!   handle, and not D names: N such lines were N * D names when each block held
//!   a copy (F1 of the review of M3.1: 5.6 billion names at the side cap). The
//!   arena has at most one node for each container start, so at most one for each
//!   marker byte of the text, and it is bounded by the node budget of the walk.
//!
//! * **Options.** Table, footnotes, front matter `---`, and both kinds of
//!   definition left in place (`leave_link_reference_definitions` and
//!   `leave_footnote_definitions`, or a changed definition is invisible and a
//!   footnote body moves under the last heading). Everything else is the default:
//!   autolink and HEEx stay off (two quadratic-time advisories), and
//!   `broken_link_callback` is never set, because it would run our code per link.
//! * **Bounds, counters only (I5).** A side over `MAX_MARKDOWN_SIDE_BYTES` is not
//!   parsed. The parse is cancelled after `len / 64 + 1024` calls of the cancel
//!   callback (a real document needs at most 4.1 per KiB, the worst input found
//!   70). The walk stops after `4 * len + 4096` nodes (2.5 per byte is the most
//!   found). The cancel bounds time, and only best-effort: comrak asks it between
//!   steps (a line, an inline or a node, every 256 of them) and does not enforce
//!   it inside one step (upstream issue 886), so one step can run past the budget.
//!   The side cap is the hard bound, on memory (cancelling frees little: most of
//!   it is allocated before the budget is spent) and on the time of one step.
//!   The hostile matrix of spike A is pinned in the tests at the side cap, by
//!   counters only. Rerun it on every comrak bump.
//! * **No recursion (R60).** A block quote has no depth limit (`>` repeated
//!   500,000 times is 500,000 deep). The walk is `traverse()` with a heading stack
//!   and the arena of containers in `Vec`s, and never recurses over comrak nodes.
//! * **Ranges.** comrak gives 1-based line and byte column, end inclusive. The
//!   quirks (spike A, section 5): the end includes trailing spaces, so they are
//!   trimmed; later lines of a block in a container keep their `> ` or indent
//!   inside the range, and Task 49 strips them before it splits sentences; a
//!   setext heading ends with its underline, so its text is cut by hand; a table
//!   cell can have an inverted position, so only rows are used; the table
//!   delimiter row is no node, so it is emitted as a `TableRow` block; line 1
//!   counts BOM bytes; the Document ends at `N:0` or `1:1-0:0`, so it is never
//!   read. Every position goes through `byte_range`, which uses `str::get`, so a
//!   position that is not a range of the text is refused and never panics.
//! * **A bad position.** If comrak gives a position that is not a range of the
//!   text, `parse_markdown` returns `Cancelled`: the file keeps its plain diff
//!   and the reason of a spent budget. Not seen on 465,086 nodes of real files.
//! * **A heading's own path.** `heading_path` holds the headings above a block.
//!   A heading's path leaves out itself, so two sections with the same title
//!   under different parents differ. A heading inside a quote or a list is a
//!   `Heading` block that does not change the path of the blocks after it.
//! * **Items with no text.** An empty list item has no leaf block and so no
//!   block of its own.

use std::cell::Cell;
use std::ops::Range;

use comrak::arena_tree::NodeEdge;
use comrak::nodes::{Node, NodeValue};
use comrak::{Arena, Options, try_parse_document};
use serde::Serialize;

/// The longest Markdown side that is parsed, in bytes. The largest Markdown file
/// found in 1,255 real ones is 209,859 bytes. The worst input measured needs about
/// 550 MiB of memory per MiB, so this bounds one parse near 275 MiB.
pub(crate) const MAX_MARKDOWN_SIDE_BYTES: usize = 512 * 1024;

/// A leaf block of a document. The JSON names are the snake case of the
/// variants (`table_row`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Heading,
    Paragraph,
    TableRow,
    CodeBlock,
    HtmlBlock,
    LinkDefinition,
    FrontMatter,
}

#[cfg(test)]
impl BlockKind {
    /// Every variant, for the schema tests. `schema::tests` checks the list
    /// against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[BlockKind] = &[
        BlockKind::Heading,
        BlockKind::Paragraph,
        BlockKind::TableRow,
        BlockKind::CodeBlock,
        BlockKind::HtmlBlock,
        BlockKind::LinkDefinition,
        BlockKind::FrontMatter,
    ];
}

/// A block that holds other blocks. It is never a block of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    ListItem,
    BlockQuote,
    FootnoteDefinition,
}

impl Container {
    /// The bytes of the JSON string of the name, with its quotes. The match has
    /// no wildcard, so a new variant does not compile until it is here; a test
    /// compares each variant of `Container::ALL` with serde_json.
    pub(crate) fn json_len(self) -> usize {
        let name = match self {
            Container::ListItem => "list_item",
            Container::BlockQuote => "block_quote",
            Container::FootnoteDefinition => "footnote_definition",
        };
        name.len() + 2
    }
}

#[cfg(test)]
impl Container {
    /// Every variant, for the schema tests.
    pub(crate) const ALL: &[Container] = &[
        Container::ListItem,
        Container::BlockQuote,
        Container::FootnoteDefinition,
    ];
}

/// A handle to the chain of containers around a block, an index into
/// `MdDoc::chains`. `Chain::NONE` is no container. A chain is stored once, as a
/// node that points to its parent, so a block holds four bytes and not a copy of
/// its nesting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Chain(pub u32);

impl Chain {
    /// The chain of a block with no container around it.
    pub(crate) const NONE: Chain = Chain(u32::MAX);
}

/// One container, in the arena of `MdDoc::chains`: made once when the walk sees
/// the container open, and shared by every block inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChainNode {
    /// The container around this one, or `Chain::NONE` for an outermost one.
    pub parent: Chain,
    pub kind: Container,
    /// The number of containers in the chain, this one included.
    pub depth: u32,
    /// How many of them are block quotes.
    pub quotes: u32,
    /// The JSON bytes of the names of the whole chain, as `containers` writes
    /// them: for each entry the length of its name with quotes, and a comma.
    /// Saturating.
    pub json_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MdBlock {
    pub kind: BlockKind,
    /// The containers around the block, outermost first, as a handle into
    /// `MdDoc::chains`. Read it with `MdDoc::depth`, `quotes`, `json_bytes` and
    /// `containers`.
    pub chain: Chain,
    /// The byte ranges of the text of the headings above the block, outermost
    /// first, at most 6.
    pub heading_path: Vec<Range<usize>>,
    /// Bytes of the input, trailing spaces trimmed.
    pub range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MdDoc {
    /// In document order.
    pub blocks: Vec<MdBlock>,
    /// The containers of the blocks, one node for each container the walk saw
    /// open, parents before children.
    pub chains: Vec<ChainNode>,
    /// How often the cancel callback ran.
    pub calls: u64,
    /// How many nodes the walk saw.
    pub nodes: u64,
}

#[cfg(test)]
thread_local! {
    /// How many container names `MdDoc::containers` has written to a `Vec` on
    /// this thread. A test reads it to see that nothing copies a chain that it
    /// does not need to.
    pub(crate) static CONTAINER_ENTRIES: Cell<u64> = const { Cell::new(0) };
}

/// Add a container to the arena, under `parent`, and give its handle. `None` if
/// the arena has no room for another handle (more than `u32::MAX - 1` nodes,
/// which the node budget of the walk is far under).
pub(crate) fn push_chain(
    chains: &mut Vec<ChainNode>,
    parent: Chain,
    kind: Container,
) -> Option<Chain> {
    let id = u32::try_from(chains.len())
        .ok()
        .filter(|&i| i != u32::MAX)?;
    let (depth, quotes, json_bytes) = usize::try_from(parent.0)
        .ok()
        .and_then(|i| chains.get(i))
        .map_or((0, 0, 0), |p| (p.depth, p.quotes, p.json_bytes));
    chains.push(ChainNode {
        parent,
        kind,
        depth: depth.saturating_add(1),
        quotes: quotes.saturating_add(u32::from(kind == Container::BlockQuote)),
        json_bytes: json_bytes.saturating_add(kind.json_len().saturating_add(1)),
    });
    Some(Chain(id))
}

impl MdDoc {
    fn chain_node(&self, chain: Chain) -> Option<&ChainNode> {
        usize::try_from(chain.0)
            .ok()
            .and_then(|i| self.chains.get(i))
    }

    /// How many containers are around a block. O(1).
    pub(crate) fn depth(&self, chain: Chain) -> usize {
        self.chain_node(chain)
            .map_or(0, |n| usize::try_from(n.depth).unwrap_or(usize::MAX))
    }

    /// How many of them are block quotes. O(1).
    pub(crate) fn quotes(&self, chain: Chain) -> usize {
        self.chain_node(chain)
            .map_or(0, |n| usize::try_from(n.quotes).unwrap_or(usize::MAX))
    }

    /// The JSON bytes of their names, as `containers_bytes` counts a list. O(1).
    pub(crate) fn json_bytes(&self, chain: Chain) -> usize {
        self.chain_node(chain).map_or(0, |n| n.json_bytes)
    }

    /// The containers around a block, outermost first. It allocates, a name for
    /// each level: call it only where a node is made. The walk up the chain takes
    /// at most `depth` steps and at most one for each node of the arena, so a
    /// chain that is not one (a forged `MdDoc`) ends.
    pub(crate) fn containers(&self, chain: Chain) -> Vec<Container> {
        let steps = self.depth(chain).min(self.chains.len());
        let mut out = Vec::with_capacity(steps);
        let mut at = chain;
        while out.len() < steps {
            let Some(n) = self.chain_node(at) else { break };
            out.push(n.kind);
            at = n.parent;
        }
        out.reverse();
        #[cfg(test)]
        CONTAINER_ENTRIES.with(|c| c.set(c.get().saturating_add(out.len() as u64)));
        out
    }
}

/// Why a side has no blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MdStop {
    SideTooLarge,
    /// The parse ran out of calls, or comrak gave a position that is not a range
    /// of the text.
    Cancelled,
    NodeBudget,
}

/// The three bounds of one parse.
#[derive(Debug, Clone, Copy)]
struct Limits {
    side: usize,
    calls: u64,
    nodes: u64,
}

impl Limits {
    fn for_len(len: usize) -> Limits {
        let len = u64::try_from(len).unwrap_or(u64::MAX);
        Limits {
            side: MAX_MARKDOWN_SIDE_BYTES,
            calls: (len / 64).saturating_add(1024),
            nodes: len.saturating_mul(4).saturating_add(4096),
        }
    }
}

fn options() -> Options<'static> {
    let mut o = Options::default();
    o.extension.table = true;
    o.extension.footnotes = true;
    o.extension.front_matter_delimiter = Some("---".to_string());
    o.parse.leave_link_reference_definitions = true;
    o.parse.leave_footnote_definitions = true;
    o
}

/// Byte offsets where each line starts. A line ends at `\n`, `\r\n` or a lone
/// `\r`, as comrak counts them.
pub(super) fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    let mut i = 0;
    while i < bytes.len() {
        match bytes.get(i) {
            Some(b'\n') => starts.push(i + 1),
            Some(b'\r') => {
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                starts.push(i + 1);
            }
            _ => {}
        }
        i += 1;
    }
    starts
}

/// A comrak position (1-based line, 1-based byte column, end inclusive) as a
/// half-open byte range, or `None` if it is not a range of `text`: a line or
/// column of 0, a line past the last, an end before the start, an end past the
/// text, or a cut inside a character.
fn byte_range(
    text: &str,
    starts: &[usize],
    start: (usize, usize),
    end: (usize, usize),
) -> Option<Range<usize>> {
    let s = starts
        .get(start.0.checked_sub(1)?)?
        .checked_add(start.1.checked_sub(1)?)?;
    let e = starts.get(end.0.checked_sub(1)?)?.checked_add(end.1)?;
    (s <= e && text.get(s..e).is_some()).then_some(s..e)
}

/// The range without its trailing spaces and tabs.
fn trim_end(text: &str, mut r: Range<usize>) -> Range<usize> {
    let bytes = text.as_bytes();
    while r.end > r.start && matches!(bytes.get(r.end - 1), Some(b' ' | b'\t')) {
        r.end -= 1;
    }
    r
}

/// The text of a heading inside `s`, the source of the whole heading: a range
/// of `s`. A setext heading is every line but the underline. An ATX heading is
/// what follows the opening `#`s and the white space after them, up to an
/// optional closing sequence of `#`s.
pub(super) fn heading_text_span(s: &str, setext: bool) -> Range<usize> {
    if setext {
        // Everything before the line of the underline.
        let before = s
            .get(..s.rfind(['\n', '\r']).unwrap_or(s.len()))
            .unwrap_or(s);
        let text = before.trim_end_matches([' ', '\t', '\r', '\n']);
        return 0..text.len();
    }
    let after_hashes = s.trim_start_matches('#');
    let body = after_hashes.trim_start_matches([' ', '\t']);
    let start = s.len() - body.len();
    let mut body = body.trim_end_matches([' ', '\t']);
    if body.ends_with('#') {
        // A closing sequence needs a space or tab before it, or is all of it.
        let before = body.trim_end_matches('#');
        if before.is_empty() || before.ends_with([' ', '\t']) {
            body = before.trim_end_matches([' ', '\t']);
        }
    }
    start..start + body.len()
}

/// What a node is to the walk.
enum Role {
    Container(Container),
    Leaf(BlockKind),
    Heading { level: u8, setext: bool },
    TableRow { header: bool },
    Other,
}

fn role(value: &NodeValue) -> Role {
    match value {
        NodeValue::Item(_) | NodeValue::TaskItem(_) => Role::Container(Container::ListItem),
        NodeValue::BlockQuote => Role::Container(Container::BlockQuote),
        NodeValue::FootnoteDefinition(_) => Role::Container(Container::FootnoteDefinition),
        NodeValue::Paragraph => Role::Leaf(BlockKind::Paragraph),
        NodeValue::CodeBlock(_) => Role::Leaf(BlockKind::CodeBlock),
        NodeValue::HtmlBlock(_) => Role::Leaf(BlockKind::HtmlBlock),
        NodeValue::LinkReferenceDefinition(_) => Role::Leaf(BlockKind::LinkDefinition),
        NodeValue::FrontMatter(_) => Role::Leaf(BlockKind::FrontMatter),
        NodeValue::Heading(h) => Role::Heading {
            level: h.level,
            setext: h.setext,
        },
        NodeValue::TableRow(r) => Role::TableRow { header: r.header },
        _ => Role::Other,
    }
}

/// The state of one walk.
struct Walk<'t> {
    text: &'t str,
    starts: &'t [usize],
    blocks: Vec<MdBlock>,
    /// Open top-level headings: level and text range. Strictly rising levels, so
    /// at most 6.
    headings: Vec<(u8, Range<usize>)>,
    /// The arena of containers, and the handle of the one that is open now.
    chains: Vec<ChainNode>,
    current: Chain,
}

impl Walk<'_> {
    fn range(&self, n: Node<'_>) -> Result<Range<usize>, MdStop> {
        let sp = n.data().sourcepos;
        byte_range(
            self.text,
            self.starts,
            (sp.start.line, sp.start.column),
            (sp.end.line, sp.end.column),
        )
        .map(|r| trim_end(self.text, r))
        .ok_or(MdStop::Cancelled)
    }

    fn path(&self) -> Vec<Range<usize>> {
        self.headings.iter().map(|(_, r)| r.clone()).collect()
    }

    fn emit(&mut self, kind: BlockKind, range: Range<usize>) {
        let block = MdBlock {
            kind,
            chain: self.current,
            heading_path: self.path(),
            range,
        };
        self.blocks.push(block);
    }

    /// The text of a heading, as a range inside the heading's own range.
    fn heading_text(&self, whole: &Range<usize>, setext: bool) -> Range<usize> {
        let s = self.text.get(whole.clone()).unwrap_or("");
        let r = heading_text_span(s, setext);
        whole.start + r.start..whole.start + r.end
    }

    /// The table delimiter row is no comrak node: it is the line after the header
    /// row, without the prefix of its containers.
    fn delimiter_row(&self, header: &Range<usize>, table_end: usize) -> Option<Range<usize>> {
        let last = header.end.checked_sub(1)?;
        let next = self.starts.partition_point(|&s| s <= last);
        let from = *self.starts.get(next)?;
        let to = self
            .starts
            .get(next + 1)
            .copied()
            .unwrap_or(self.text.len());
        let line = self.text.get(from..to)?.trim_end_matches(['\r', '\n']);
        let body = line.trim_start_matches([' ', '\t', '>']);
        let start = from + (line.len() - body.len());
        let r = trim_end(self.text, start..from + line.len());
        (r.start < r.end && r.end <= table_end).then_some(r)
    }

    fn start(&mut self, n: Node<'_>) -> Result<(), MdStop> {
        let role = role(&n.data().value);
        match role {
            // One node for each container that opens, under the one that is
            // open: the blocks inside share it. The node budget of the walk has
            // counted this container already.
            Role::Container(c) => {
                self.current =
                    push_chain(&mut self.chains, self.current, c).ok_or(MdStop::NodeBudget)?;
            }
            Role::Leaf(kind) => {
                let r = self.range(n)?;
                self.emit(kind, r);
            }
            Role::Heading { level, setext } => {
                let r = self.range(n)?;
                let top = n
                    .parent()
                    .is_some_and(|p| matches!(p.data().value, NodeValue::Document));
                if top {
                    while self.headings.last().is_some_and(|(l, _)| *l >= level) {
                        self.headings.pop();
                    }
                    let text = self.heading_text(&r, setext);
                    self.emit(BlockKind::Heading, r);
                    self.headings.push((level, text));
                } else {
                    self.emit(BlockKind::Heading, r);
                }
            }
            Role::TableRow { header } => {
                let r = self.range(n)?;
                let table = n.parent().map(|p| self.range(p)).transpose()?;
                if header
                    && let Some(table) = table
                    && let Some(d) = self.delimiter_row(&r, table.end)
                {
                    self.emit(BlockKind::TableRow, r);
                    self.emit(BlockKind::TableRow, d);
                } else {
                    self.emit(BlockKind::TableRow, r);
                }
            }
            Role::Other => {}
        }
        Ok(())
    }

    fn end(&mut self, n: Node<'_>) {
        if matches!(role(&n.data().value), Role::Container(_)) {
            self.current = usize::try_from(self.current.0)
                .ok()
                .and_then(|i| self.chains.get(i))
                .map_or(Chain::NONE, |n| n.parent);
        }
    }
}

/// Walk the tree with `traverse()`: no recursion over comrak nodes (R60).
type Walked = (Vec<MdBlock>, Vec<ChainNode>, u64);

fn walk(text: &str, root: Node<'_>, node_limit: u64) -> Result<Walked, MdStop> {
    let starts = line_starts(text);
    let mut w = Walk {
        text,
        starts: &starts,
        blocks: Vec::new(),
        headings: Vec::new(),
        chains: Vec::new(),
        current: Chain::NONE,
    };
    let mut nodes: u64 = 0;
    for edge in root.traverse() {
        match edge {
            NodeEdge::Start(n) => {
                nodes = nodes.saturating_add(1);
                if nodes > node_limit {
                    return Err(MdStop::NodeBudget);
                }
                w.start(n)?;
            }
            NodeEdge::End(n) => w.end(n),
        }
    }
    Ok((w.blocks, w.chains, nodes))
}

/// Parse under `limits`. Returns the number of cancel calls with the result.
fn run(text: &str, limits: Limits) -> (u64, Result<MdDoc, MdStop>) {
    if text.len() > limits.side {
        return (0, Err(MdStop::SideTooLarge));
    }
    let calls = Cell::new(0u64);
    let cancel = || {
        calls.set(calls.get().saturating_add(1));
        calls.get() > limits.calls
    };
    let arena = Arena::new();
    let options = options();
    let result = match try_parse_document(&arena, text, &options, &cancel) {
        Err(_) => Err(MdStop::Cancelled),
        Ok(root) => walk(text, root, limits.nodes).map(|(blocks, chains, nodes)| MdDoc {
            blocks,
            chains,
            calls: calls.get(),
            nodes,
        }),
    };
    (calls.get(), result)
}

/// Parse one side of a file into blocks, under the bounds in the module doc.
pub(crate) fn parse_markdown(text: &str) -> Result<MdDoc, MdStop> {
    run(text, Limits::for_len(text.len())).1
}

/// The slow tests of this module and of `clauses` take this lock, so at most one
/// of them runs at a time. `task ci` runs about 750 tests on all cores, and some
/// older tests have a 60 second limit that a crowded machine already brushes.
/// These tests spend about 40 CPU seconds in a debug build.
#[cfg(test)]
static HEAVY: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) fn heavy() -> std::sync::MutexGuard<'static, ()> {
    HEAVY.lock().unwrap_or_else(|e| e.into_inner())
}

/// `d` quotes, then `n` link definitions, one on each line: the first on the
/// line of the quotes, the others lazy continuation lines with no marker. Each
/// definition is a block, and each is `d` containers deep. The shape of F1 of
/// the review of M3.1: `n` blocks with `d` containers each is `d * n` entries if
/// each block holds its own copy of them.
#[cfg(test)]
pub(crate) fn lazy_definitions(d: usize, n: usize) -> String {
    "> ".repeat(d) + "[a]:b\n" + &"[a]:b\n".repeat(n.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// What a test reads of one block.
    #[derive(Debug, PartialEq)]
    struct Seen<'t> {
        kind: BlockKind,
        containers: Vec<Container>,
        path: Vec<&'t str>,
        text: &'t str,
    }

    fn seen(text: &str) -> Vec<Seen<'_>> {
        let doc = parse_markdown(text).expect("parses");
        doc.blocks
            .iter()
            .map(|b| Seen {
                kind: b.kind,
                containers: doc.containers(b.chain),
                path: b
                    .heading_path
                    .iter()
                    .map(|r| text.get(r.clone()).expect("heading range slices"))
                    .collect(),
                text: text.get(b.range.clone()).expect("block range slices"),
            })
            .collect()
    }

    /// Kind and text of each block.
    fn kt(text: &str) -> Vec<(BlockKind, &str)> {
        seen(text).into_iter().map(|s| (s.kind, s.text)).collect()
    }

    fn on_stack<R: Send + 'static>(
        name: &str,
        kib: usize,
        f: impl FnOnce() -> R + Send + 'static,
    ) -> R {
        std::thread::Builder::new()
            .name(name.into())
            .stack_size(kib * 1024)
            .spawn(f)
            .expect("spawns")
            .join()
            .expect("the thread finishes")
    }

    const SPEC: &str = "docs/superpowers/specs/2026-12-19-review-tool-design.md";

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    // ---- options -----------------------------------------------------------

    #[test]
    fn front_matter_is_one_block_and_not_a_heading() {
        let text = "---\ntitle: x\n---\n\n# H\n";
        assert_eq!(
            kt(text),
            [
                (BlockKind::FrontMatter, "---\ntitle: x\n---"),
                (BlockKind::Heading, "# H"),
            ]
        );
    }

    #[test]
    fn a_link_definition_is_a_block_in_place() {
        let text = "# One\n\n[ref]: https://example.com \"t\"\n\nText [ref].\n";
        assert_eq!(
            kt(text),
            [
                (BlockKind::Heading, "# One"),
                (
                    BlockKind::LinkDefinition,
                    "[ref]: https://example.com \"t\""
                ),
                (BlockKind::Paragraph, "Text [ref]."),
            ]
        );
    }

    #[test]
    fn a_footnote_definition_stays_where_it_is_written() {
        let text = "# One\n\nText[^1].\n\n[^1]: Body of one.\n\n## Two\n\nMore.\n";
        let blocks = seen(text);
        let body = blocks
            .iter()
            .find(|b| b.text == "Body of one.")
            .expect("the footnote body is a block");
        assert_eq!(body.containers, [Container::FootnoteDefinition]);
        assert_eq!(body.path, ["One"], "not moved under the last heading");
        let order: Vec<&str> = blocks.iter().map(|b| b.text).collect();
        assert_eq!(
            order,
            ["# One", "Text[^1].", "Body of one.", "## Two", "More."]
        );
    }

    #[test]
    fn table_rows_are_blocks() {
        let text = "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n";
        assert_eq!(
            kt(text),
            [
                (BlockKind::TableRow, "| a | b |"),
                (BlockKind::TableRow, "|---|---|"),
                (BlockKind::TableRow, "| 1 | 2 |"),
                (BlockKind::TableRow, "| 3 | 4 |"),
            ]
        );
    }

    #[test]
    fn code_and_html_blocks_are_blocks() {
        let text = "```\n# not a heading\n```\n\n    # nor this\n\n<div>\n# nor this\n</div>\n";
        assert_eq!(
            kt(text),
            [
                (BlockKind::CodeBlock, "```\n# not a heading\n```"),
                (BlockKind::CodeBlock, "# nor this"),
                (BlockKind::HtmlBlock, "<div>\n# nor this\n</div>"),
            ]
        );
    }

    // ---- the eight position quirks of spike A, section 5 -------------------

    #[test]
    fn quirk_1_trailing_spaces_are_outside_the_range() {
        let text = "## Closing ##   \n\nPara with spaces   \n\n- item  \n\n[a]: /b  \n";
        assert_eq!(
            kt(text),
            [
                (BlockKind::Heading, "## Closing ##"),
                (BlockKind::Paragraph, "Para with spaces"),
                (BlockKind::Paragraph, "item"),
                (BlockKind::LinkDefinition, "[a]: /b"),
            ]
        );
    }

    #[test]
    fn quirk_2_later_lines_of_a_container_keep_their_prefix() {
        let text = "> quote para\n> more\n\n- item one\n  continued\n";
        let blocks = seen(text);
        assert_eq!(blocks[0].text, "quote para\n> more");
        assert_eq!(blocks[0].containers, [Container::BlockQuote]);
        assert_eq!(blocks[1].text, "item one\n  continued");
        assert_eq!(blocks[1].containers, [Container::ListItem]);
        // A lazy continuation line has no prefix to keep.
        assert_eq!(kt("> lazy\ncontinued\n")[0].1, "lazy\ncontinued");
    }

    #[test]
    fn quirk_3_a_setext_heading_includes_its_underline_and_its_text_does_not() {
        let text = "Title\n=====\n\nbody\n\nSub\n---\n\ntext";
        let blocks = seen(text);
        assert_eq!(blocks[0].kind, BlockKind::Heading);
        assert_eq!(blocks[0].text, "Title\n=====");
        assert_eq!(blocks[1].path, ["Title"]);
        assert_eq!(blocks[2].text, "Sub\n---");
        assert_eq!(blocks[2].path, ["Title"]);
        assert_eq!(blocks[3].path, ["Title", "Sub"]);
    }

    #[test]
    fn quirk_4_a_missing_table_cell_does_not_disturb_the_row() {
        let text = "| a | b |\n|---|---|\n| only one |\n| x | y | z |\n";
        let rows = kt(text);
        assert_eq!(
            rows,
            [
                (BlockKind::TableRow, "| a | b |"),
                (BlockKind::TableRow, "|---|---|"),
                (BlockKind::TableRow, "| only one |"),
                (BlockKind::TableRow, "| x | y | z |"),
            ]
        );
        let doc = parse_markdown(text).expect("parses");
        assert!(doc.blocks.iter().all(|b| b.range.start < b.range.end));
    }

    #[test]
    fn quirk_5_the_table_delimiter_row_is_a_table_row_block() {
        // An alignment change is a change of this line only.
        let text = "| a | b |\n| :-- | --: |\n";
        assert_eq!(
            kt(text),
            [
                (BlockKind::TableRow, "| a | b |"),
                (BlockKind::TableRow, "| :-- | --: |"),
            ]
        );
        // Without the prefix of its container, and in the container of its table.
        let quoted = seen("> | a |\n> |---|\n> | b |\n");
        let texts: Vec<&str> = quoted.iter().map(|b| b.text).collect();
        assert_eq!(texts, ["| a |", "|---|", "| b |"]);
        assert!(
            quoted
                .iter()
                .all(|b| b.containers == [Container::BlockQuote])
        );
        // After a paragraph, and with no leading pipe.
        assert_eq!(
            kt("para\n a | b\n---|---\n 1 | 2\n"),
            [
                (BlockKind::Paragraph, "para"),
                (BlockKind::TableRow, "a | b"),
                (BlockKind::TableRow, "---|---"),
                (BlockKind::TableRow, "1 | 2"),
            ]
        );
    }

    #[test]
    fn quirk_6_bom_bytes_count_on_line_one() {
        let text = "\u{feff}# Title\n\ntext\n";
        let doc = parse_markdown(text).expect("parses");
        assert_eq!(doc.blocks[0].range, 3..10);
        assert_eq!(text.get(3..10), Some("# Title"));
        assert_eq!(kt(text)[1], (BlockKind::Paragraph, "text"));
        let after = seen("\u{feff}# A\n\ntext\n");
        assert_eq!(after[1].path, ["A"]);
    }

    #[test]
    fn quirk_7_the_end_of_the_document_is_never_a_range() {
        // comrak ends the Document at `2:0` here. No block takes it.
        let text = "a\n\n";
        assert_eq!(kt(text), [(BlockKind::Paragraph, "a")]);
        let starts = line_starts(text);
        assert_eq!(byte_range(text, &starts, (1, 1), (2, 0)), Some(0..2));
        assert_eq!(kt("a\n\n\n\n"), [(BlockKind::Paragraph, "a")]);
    }

    #[test]
    fn quirk_8_an_empty_file_has_no_range() {
        let doc = parse_markdown("").expect("parses");
        assert!(doc.blocks.is_empty());
        // comrak ends the Document at `0:0`, before it starts.
        let starts = line_starts("");
        assert_eq!(byte_range("", &starts, (1, 1), (0, 0)), None);
        assert!(parse_markdown("\n").expect("parses").blocks.is_empty());
        assert!(
            parse_markdown("  \n\n \t\n")
                .expect("parses")
                .blocks
                .is_empty()
        );
    }

    // ---- positions to bytes ------------------------------------------------

    #[test]
    fn line_starts_follow_comrak_line_ends() {
        assert_eq!(line_starts(""), [0]);
        assert_eq!(line_starts("a\nb\n"), [0, 2, 4]);
        assert_eq!(line_starts("a\r\nb\r\n"), [0, 3, 6]);
        assert_eq!(line_starts("a\rb\rc"), [0, 2, 4]);
        assert_eq!(line_starts("a\n\rb"), [0, 2, 3]);
    }

    #[test]
    fn byte_range_refuses_what_is_not_a_range_of_the_text() {
        let text = "ab\ncé\n";
        let starts = line_starts(text);
        // Whole lines, ends inclusive.
        assert_eq!(byte_range(text, &starts, (1, 1), (1, 2)), Some(0..2));
        assert_eq!(byte_range(text, &starts, (2, 1), (2, 3)), Some(3..6));
        // Line 0 and column 0 start nothing.
        assert_eq!(byte_range(text, &starts, (0, 1), (1, 1)), None);
        assert_eq!(byte_range(text, &starts, (1, 0), (1, 1)), None);
        // Past the last line, and past the end of the text.
        assert_eq!(byte_range(text, &starts, (9, 1), (9, 2)), None);
        assert_eq!(byte_range(text, &starts, (1, 1), (9, 1)), None);
        assert_eq!(byte_range(text, &starts, (2, 1), (2, 99)), None);
        // Start after end.
        assert_eq!(byte_range(text, &starts, (2, 1), (1, 1)), None);
        assert_eq!(byte_range(text, &starts, (3, 12), (3, 11)), None);
        // Inside `é` (bytes 4 and 5 of the text).
        assert_eq!(byte_range(text, &starts, (2, 3), (2, 3)), None);
        assert_eq!(byte_range(text, &starts, (2, 1), (2, 2)), None);
        // No overflow on a huge position.
        assert_eq!(
            byte_range(text, &starts, (1, usize::MAX), (1, usize::MAX)),
            None
        );
        assert_eq!(byte_range(text, &starts, (1, 1), (usize::MAX, 1)), None);
    }

    // ---- other documents ---------------------------------------------------

    #[test]
    fn a_crlf_file_and_a_lone_cr_file_give_the_same_blocks_as_lf() {
        let lf = "# T\n\nPara one\nline two\n\n- it\n";
        let crlf = lf.replace('\n', "\r\n");
        let cr = lf.replace('\n', "\r");
        let kinds = |t: &str| -> Vec<(BlockKind, String)> {
            kt(t)
                .into_iter()
                .map(|(k, s)| (k, s.replace("\r\n", " ").replace(['\r', '\n'], " ")))
                .collect()
        };
        assert_eq!(kinds(&crlf), kinds(lf));
        assert_eq!(kinds(&cr), kinds(lf));
        assert_eq!(kt(&crlf)[1].1, "Para one\r\nline two");
        assert_eq!(seen(&crlf)[2].path, ["T"]);
        assert_eq!(kt(&cr)[1].1, "Para one\rline two");
    }

    #[test]
    fn tabs_after_a_marker_do_not_shift_the_range() {
        let text = "-\titem\n\n>\tquote\n\n1.\tnumbered\n";
        assert_eq!(
            kt(text),
            [
                (BlockKind::Paragraph, "item"),
                (BlockKind::Paragraph, "quote"),
                (BlockKind::Paragraph, "numbered"),
            ]
        );
        assert_eq!(kt("# T\t \n")[0].1, "# T");
    }

    #[test]
    fn non_ascii_headings_are_byte_ranges() {
        let text = "# Titel éè 日本\n\n## Ünïcode ΩΩ\n\nText ω.\n";
        let blocks = seen(text);
        assert_eq!(blocks[0].text, "# Titel éè 日本");
        assert_eq!(blocks[1].path, ["Titel éè 日本"]);
        assert_eq!(blocks[1].text, "## Ünïcode ΩΩ");
        assert_eq!(blocks[2].path, ["Titel éè 日本", "Ünïcode ΩΩ"]);
        assert_eq!(blocks[2].text, "Text ω.");
    }

    #[test]
    fn a_list_item_is_a_container_and_its_text_is_its_own_leaf_blocks() {
        let text = "- item one\n  continued\n  - nested\n\n    para in nested\n- second\n";
        let want = [
            ("item one\n  continued", vec![Container::ListItem]),
            ("nested", vec![Container::ListItem, Container::ListItem]),
            (
                "para in nested",
                vec![Container::ListItem, Container::ListItem],
            ),
            ("second", vec![Container::ListItem]),
        ];
        let got: Vec<(&str, Vec<Container>)> = seen(text)
            .into_iter()
            .map(|b| (b.text, b.containers))
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn quotes_nest_and_a_code_block_in_an_item_keeps_its_container() {
        let seen_q = seen("> a\n>\n> > b\n");
        assert_eq!(seen_q[0].containers, [Container::BlockQuote]);
        assert_eq!(
            seen_q[1].containers,
            [Container::BlockQuote, Container::BlockQuote]
        );
        let item = seen("- item\n\n  ```\n  code\n  ```\n");
        assert_eq!(item[1].kind, BlockKind::CodeBlock);
        assert_eq!(item[1].containers, [Container::ListItem]);
        assert_eq!(item[1].text, "```\n  code\n  ```");
    }

    #[test]
    fn a_heading_in_a_quote_or_an_item_is_a_heading_and_does_not_move_the_path() {
        let text = "# Top\n\n> ## In quote\n\n- ### In item\n\nafter\n";
        let blocks = seen(text);
        assert_eq!(blocks[1].kind, BlockKind::Heading);
        assert_eq!(blocks[1].containers, [Container::BlockQuote]);
        assert_eq!(blocks[1].text, "## In quote");
        assert_eq!(blocks[1].path, ["Top"]);
        assert_eq!(blocks[2].kind, BlockKind::Heading);
        assert_eq!(blocks[2].containers, [Container::ListItem]);
        assert_eq!(blocks[2].path, ["Top"]);
        assert_eq!(blocks[3].text, "after");
        assert_eq!(blocks[3].path, ["Top"]);
    }

    #[test]
    fn heading_path_follows_levels() {
        let text = "# A\n\npa\n\n### B\n\npb\n\n## C\n\npc\n\n# D\n\npd\n";
        let got: Vec<(&str, Vec<&str>)> =
            seen(text).into_iter().map(|b| (b.text, b.path)).collect();
        assert_eq!(
            got,
            [
                ("# A", vec![]),
                ("pa", vec!["A"]),
                ("### B", vec!["A"]),
                ("pb", vec!["A", "B"]),
                ("## C", vec!["A"]),
                ("pc", vec!["A", "C"]),
                ("# D", vec![]),
                ("pd", vec!["D"]),
            ]
        );
    }

    #[test]
    fn heading_path_holds_at_most_six_entries() {
        let text = "# 1\n## 2\n### 3\n#### 4\n##### 5\n###### 6\n\nbody\n\n####### 7\n";
        let blocks = seen(text);
        let body = blocks.iter().find(|b| b.text == "body").expect("body");
        assert_eq!(body.path, ["1", "2", "3", "4", "5", "6"]);
        // Seven `#` is not a heading.
        assert_eq!(blocks.last().expect("last").kind, BlockKind::Paragraph);
    }

    #[test]
    fn heading_text_ranges() {
        let cases = [
            ("# Plain", "Plain"),
            ("## Closing ##   ", "Closing"),
            ("### a #b ###", "a #b"),
            ("#\tTabbed", "Tabbed"),
            ("# foo#", "foo#"),
            ("# a \\#", "a \\#"),
            ("## ##", ""),
            ("#", ""),
            ("   ## Indented", "Indented"),
            ("# `code` and *emphasis*", "`code` and *emphasis*"),
            ("Setext one\n===", "Setext one"),
            ("Multi\nline\n---", "Multi\nline"),
            ("Crlf setext\r\n===", "Crlf setext"),
        ];
        for (heading, text) in cases {
            let doc = format!("{heading}\nbody\n");
            let blocks = seen(&doc);
            let body = blocks.last().expect("a body");
            assert_eq!(body.text, "body", "{heading:?}");
            assert_eq!(body.path, [text], "{heading:?}");
        }
    }

    // ---- every range of real documents -------------------------------------

    fn markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("reads a directory")
            .map(|e| e.expect("entry").path())
            .collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                markdown_files(&p, out);
            } else if p.extension().is_some_and(|e| e == "md") {
                out.push(p);
            }
        }
    }

    #[test]
    fn every_range_of_the_repos_own_markdown_slices_on_char_boundaries() {
        let _heavy = heavy();
        let root = repo_root();
        let mut files = Vec::new();
        markdown_files(&root.join("docs"), &mut files);
        for e in std::fs::read_dir(&root).expect("reads the root") {
            let p = e.expect("entry").path();
            if p.is_file() && p.extension().is_some_and(|e| e == "md") {
                files.push(p);
            }
        }
        assert!(files.len() > 20, "found only {} files", files.len());
        let mut blocks_seen = 0;
        for p in &files {
            let text = std::fs::read_to_string(p).expect("reads UTF-8");
            let doc = match parse_markdown(&text) {
                Ok(d) => d,
                Err(e) => {
                    assert!(
                        e == MdStop::SideTooLarge && text.len() > MAX_MARKDOWN_SIDE_BYTES,
                        "{p:?}: {e:?}"
                    );
                    continue;
                }
            };
            let mut prev = 0;
            for b in &doc.blocks {
                let s = text.get(b.range.clone());
                let s = s.unwrap_or_else(|| panic!("{p:?}: {:?} does not slice", b.range));
                assert!(!s.is_empty(), "{p:?}: empty {:?}", b.kind);
                assert!(
                    !s.ends_with([' ', '\t', '\r', '\n']),
                    "{p:?}: {:?} ends in white space: {s:?}",
                    b.kind
                );
                assert!(
                    !s.starts_with(['\r', '\n']),
                    "{p:?}: {:?} starts at a line end: {s:?}",
                    b.kind
                );
                assert!(b.range.start >= prev, "{p:?}: blocks out of order");
                prev = b.range.start;
                assert!(b.heading_path.len() <= 6, "{p:?}: path too long");
                for h in &b.heading_path {
                    assert!(text.get(h.clone()).is_some(), "{p:?}: heading {h:?}");
                    assert!(h.end <= b.range.start, "{p:?}: heading after its block");
                }
                blocks_seen += 1;
            }
        }
        assert!(blocks_seen > 1000, "only {blocks_seen} blocks");
    }

    // ---- bounds ------------------------------------------------------------

    /// One header row of 3 columns, then rows of `x`: comrak fills the missing
    /// cells, so one byte becomes 2.5 nodes and the parse needs 70 calls per KiB.
    fn short_row_table(len: usize) -> String {
        let mut s = String::from("|a|a|a\n|-|-|-\n");
        while s.len() < len {
            s.push_str("x\n");
        }
        s.truncate(len);
        s
    }

    #[test]
    fn limits_are_a_function_of_the_length() {
        let l = Limits::for_len(1 << 20);
        assert_eq!(l.side, MAX_MARKDOWN_SIDE_BYTES);
        assert_eq!(l.calls, (1 << 20) / 64 + 1024);
        assert_eq!(l.nodes, 4 * (1 << 20) + 4096);
        let big = Limits::for_len(usize::MAX);
        assert_eq!(big.nodes, u64::MAX);
    }

    #[test]
    fn the_cancel_callback_stops_the_worst_table_within_its_budget() {
        let _heavy = heavy();
        let len = 1 << 20;
        let text = short_row_table(len);
        let limits = Limits {
            side: len,
            ..Limits::for_len(len)
        };
        let (calls, r) = run(&text, limits);
        assert_eq!(r, Err(MdStop::Cancelled));
        assert_eq!(calls, limits.calls + 1);
        assert!(calls <= (len as u64) / 64 + 1025);
    }

    #[test]
    fn the_worst_table_at_the_side_cap_is_cancelled_by_parse_markdown() {
        let _heavy = heavy();
        let text = short_row_table(MAX_MARKDOWN_SIDE_BYTES);
        assert_eq!(parse_markdown(&text), Err(MdStop::Cancelled));
    }

    #[test]
    fn without_the_cancel_the_worst_table_parses_and_stays_under_the_node_budget() {
        let len = 64 * 1024;
        let text = short_row_table(len);
        let limits = Limits {
            calls: u64::MAX,
            ..Limits::for_len(len)
        };
        let (calls, r) = run(&text, limits);
        let doc = r.expect("parses with no call budget");
        assert_eq!(doc.calls, calls);
        assert!(
            doc.calls > Limits::for_len(len).calls,
            "it needs more than the shipped budget"
        );
        // Spike A: at most 2.5 nodes per byte, against a budget of 4 per byte.
        assert!(doc.nodes <= limits.nodes);
        assert!(doc.nodes > 2 * len as u64, "about 2.5 nodes per byte");
    }

    #[test]
    fn a_real_document_needs_at_most_ten_calls_per_kib() {
        let text = std::fs::read_to_string(repo_root().join(SPEC)).expect("reads the spec");
        let doc = parse_markdown(&text).expect("parses");
        assert!(text.len() > 4096);
        assert!(
            doc.calls * 1024 <= 10 * text.len() as u64,
            "{} calls for {} bytes",
            doc.calls,
            text.len()
        );
    }

    #[test]
    fn a_side_over_the_cap_is_refused_before_any_parse() {
        let text = ">".repeat(1_048_576);
        let (calls, r) = run(&text, Limits::for_len(text.len()));
        assert_eq!(r, Err(MdStop::SideTooLarge));
        assert_eq!(
            calls, 0,
            "the cancel callback never ran: nothing was parsed"
        );
        assert_eq!(parse_markdown(&text), Err(MdStop::SideTooLarge));
        // One byte over the cap, and exactly the cap.
        let over = "a".repeat(MAX_MARKDOWN_SIDE_BYTES + 1);
        assert_eq!(parse_markdown(&over), Err(MdStop::SideTooLarge));
        let at = "a".repeat(MAX_MARKDOWN_SIDE_BYTES);
        assert_eq!(parse_markdown(&at).expect("parses").blocks.len(), 1);
    }

    #[test]
    fn the_node_budget_stops_the_walk() {
        // Document, Heading, Text, Paragraph, Text.
        let text = "# a\n\nb\n";
        let base = Limits::for_len(text.len());
        let (_, r) = run(text, Limits { nodes: 5, ..base });
        let doc = r.expect("5 nodes fit a budget of 5");
        assert_eq!(doc.nodes, 5);
        let (_, r) = run(text, Limits { nodes: 4, ..base });
        assert_eq!(r, Err(MdStop::NodeBudget));
        let (_, r) = run(text, Limits { nodes: 0, ..base });
        assert_eq!(r, Err(MdStop::NodeBudget));
    }

    /// `>` repeated: the deepest tree comrak builds. Parse, walk and drop on a
    /// thread with a small stack in a debug build (R60). The call budget is
    /// lifted, because `>` costs 32 calls per KiB and the shipped budget stops
    /// it at 17 (so the walk is reached by `> ` below).
    fn deep_quote_on(kib: usize) {
        let n = 500_000;
        assert!(n < MAX_MARKDOWN_SIDE_BYTES);
        let (empty, tail) = on_stack(&format!("deep-quote-{kib}"), kib, move || {
            let limits = Limits {
                calls: u64::MAX,
                ..Limits::for_len(n)
            };
            let empty = run(&">".repeat(n), limits).1.expect("parses and walks");
            let tail = run(&format!("{}a", ">".repeat(n - 1)), limits)
                .1
                .expect("parses and walks");
            (empty, tail)
        });
        assert!(empty.blocks.is_empty());
        assert_eq!(empty.nodes, n as u64 + 1);
        assert_eq!(tail.blocks.len(), 1);
        assert_eq!(tail.containers(tail.blocks[0].chain).len(), n - 1);
        assert_eq!(tail.blocks[0].range, n - 1..n);
    }

    #[test]
    fn a_500000_deep_quote_walks_on_a_2_mib_stack() {
        let _heavy = heavy();
        deep_quote_on(2048);
    }

    #[test]
    fn a_500000_deep_quote_walks_on_a_256_kib_stack() {
        let _heavy = heavy();
        deep_quote_on(256);
    }

    #[test]
    fn a_262000_deep_quote_under_the_shipped_budget_walks_on_a_256_kib_stack() {
        let _heavy = heavy();
        let text = format!("{}a", "> ".repeat(262_000));
        let doc = on_stack("deep-quote-shipped", 256, move || {
            parse_markdown(&text).expect("parses under the shipped budget")
        });
        assert_eq!(doc.blocks.len(), 1);
        assert_eq!(doc.containers(doc.blocks[0].chain).len(), 262_000);
    }

    #[test]
    fn the_deep_quote_at_the_shipped_budget_is_a_verdict() {
        let _heavy = heavy();
        let text = ">".repeat(500_000);
        assert_eq!(parse_markdown(&text), Err(MdStop::Cancelled));
    }

    /// F1 of the review of M3.1: a lazy continuation line under `d` quotes is a
    /// block `d` containers deep. The chain of containers is stored once, as one
    /// node for each container the walk saw open, and each block holds a handle.
    #[test]
    fn lazy_link_definitions_under_deep_quotes_share_one_chain_of_nodes() {
        let _heavy = heavy();
        let (d, n) = (60_000, 20_000);
        let text = lazy_definitions(d, n);
        assert_eq!(text.len(), 2 * d + 6 * n);
        let doc = parse_markdown(&text).expect("parses");
        assert_eq!(doc.blocks.len(), n, "each lazy line is a link definition");
        // One node for each container that opened: `d` quotes. Each container
        // starts at a marker, so there are at most as many as bytes of text, and
        // they were seen by the walk, which counts them in `nodes`.
        assert_eq!(doc.chains.len(), d);
        assert!(doc.chains.len() <= text.len());
        assert!(doc.chains.len() as u64 <= doc.nodes);
        let first = doc.blocks[0].chain;
        for b in &doc.blocks {
            assert_eq!(b.kind, BlockKind::LinkDefinition);
            assert_eq!(b.chain, first, "every block is inside the same containers");
        }
        // The numbers come from the node, without a walk up the chain.
        assert_eq!(doc.depth(first), d);
        assert_eq!(doc.quotes(first), d);
        assert_eq!(
            doc.json_bytes(first),
            14 * d,
            "13 bytes of name and a comma"
        );
        let all = doc.containers(first);
        assert_eq!(all.len(), d);
        assert!(all.iter().all(|c| *c == Container::BlockQuote));
        // No container: the handle of nothing, and zeros.
        assert_eq!(doc.depth(Chain::NONE), 0);
        assert_eq!(doc.quotes(Chain::NONE), 0);
        assert_eq!(doc.json_bytes(Chain::NONE), 0);
        assert!(doc.containers(Chain::NONE).is_empty());
    }

    /// The chain keeps the order and the counts of a mixed nesting.
    #[test]
    fn a_chain_has_its_depth_its_quotes_and_its_json_bytes() {
        let doc = parse_markdown("> - > x\n\n- y\n\n[^1]: z\n").expect("parses");
        let want: [(&[Container], usize); 3] = [
            (
                &[
                    Container::BlockQuote,
                    Container::ListItem,
                    Container::BlockQuote,
                ],
                2,
            ),
            (&[Container::ListItem], 0),
            (&[Container::FootnoteDefinition], 0),
        ];
        assert_eq!(doc.blocks.len(), 3);
        for (b, (containers, quotes)) in doc.blocks.iter().zip(want) {
            assert_eq!(doc.containers(b.chain), containers);
            assert_eq!(doc.depth(b.chain), containers.len());
            assert_eq!(doc.quotes(b.chain), quotes);
            let json: usize = containers.iter().map(|c| c.json_len() + 1).sum();
            assert_eq!(doc.json_bytes(b.chain), json);
        }
        // Three containers opened for the first block, one each for the others.
        assert_eq!(doc.chains.len(), 5);
    }

    /// A block and a chain handle are of a size that does not depend on the depth:
    /// the handle is four bytes, and a block is 48 (a kind and a handle, the
    /// range, and the vector of heading ranges).
    #[test]
    fn a_block_and_a_chain_handle_are_of_a_size_that_does_not_depend_on_the_depth() {
        const fn copy<T: Copy>() {}
        const _: () = copy::<Chain>();
        assert_eq!(std::mem::size_of::<Chain>(), 4);
        assert!(
            std::mem::size_of::<MdBlock>() <= 48,
            "{} bytes",
            std::mem::size_of::<MdBlock>()
        );
    }

    #[test]
    fn nesting_never_copies_text() {
        let _heavy = heavy();
        // Spike A: a first prototype copied 52 MiB out of 1 MiB. Leaf blocks do
        // not overlap, so their ranges add up to at most the text. The depths
        // of the blocks do not add up to the text in general: each lazy line
        // under D quotes is a block D deep (F1 of the review of M3.1, and
        // `lazy_link_definitions_under_deep_quotes_share_one_chain_of_nodes`),
        // which is why the containers are stored once, in an arena of at most
        // one node for each container marker. For these shapes the depths do
        // add up to at most the text, and the arena holds at most the text.
        let shapes = [
            "1. ".repeat(100_000),
            "- > ".repeat(30_000) + "x",
            "> ".repeat(30_000) + "x\n",
            format!("{}x\n\n{}y\n", "- ".repeat(5000), " ".repeat(10_000)),
            "[^a]: ".repeat(50_000),
            "[a]: b\n".repeat(50_000),
        ];
        for text in &shapes {
            let doc = parse_markdown(text).expect("parses");
            let sum: usize = doc.blocks.iter().map(|b| b.range.len()).sum();
            assert!(sum <= text.len(), "{sum} bytes of ranges in {}", text.len());
            let nest: usize = doc.blocks.iter().map(|b| doc.depth(b.chain)).sum();
            assert!(nest <= text.len(), "{nest} containers in {}", text.len());
            assert!(doc.chains.len() <= text.len());
        }
    }

    // ---- the hostile matrix of spike A, at the side cap -------------------
    //
    // Counters only (I5): the calls of the cancel callback and the nodes of the
    // walk. The cancel is best-effort inside one comrak step (upstream issue 886),
    // so these inputs pin what the shipped budget does with each shape that the
    // spike found expensive: the verdict, the calls and the node count.

    /// `unit` repeated and cut at `len` bytes (the units are ASCII).
    fn rep(unit: &str, len: usize) -> String {
        let mut s = unit.repeat(len / unit.len() + 1);
        s.truncate(len);
        s
    }

    /// `head`, then `unit` repeated, cut at `len` bytes.
    fn head_rep(head: &str, unit: &str, len: usize) -> String {
        let mut s = head.to_string();
        s.push_str(&unit.repeat(len / unit.len() + 1));
        s.truncate(len);
        s
    }

    /// Parse `text` of exactly the side cap under the shipped limits and check
    /// the counters. Returns the calls and, for an `Ok`, the document.
    fn hostile(name: &str, text: &str, cancelled: bool) -> (u64, Option<MdDoc>) {
        assert_eq!(
            text.len(),
            MAX_MARKDOWN_SIDE_BYTES,
            "{name}: built at the cap"
        );
        let limits = Limits::for_len(text.len());
        let (calls, r) = run(text, limits);
        assert!(
            calls <= text.len() as u64 / 64 + 1025,
            "{name}: {calls} calls"
        );
        match r {
            Ok(doc) => {
                assert!(!cancelled, "{name}: expected a cancel, got {} calls", calls);
                assert_eq!(doc.calls, calls, "{name}");
                assert!(doc.nodes <= limits.nodes, "{name}: {} nodes", doc.nodes);
                let sum: usize = doc.blocks.iter().map(|b| b.range.len()).sum();
                assert!(sum <= text.len(), "{name}: {sum} bytes of ranges");
                // A block can be as deep as the text is long, and many blocks
                // can be that deep (lazy lines), so the depths are not summed:
                // the arena has a node for each container that opened, at most
                // one for each byte.
                assert!(doc.chains.len() <= text.len(), "{name}: the arena");
                assert!(doc.chains.len() as u64 <= doc.nodes, "{name}: nodes");
                for b in &doc.blocks {
                    assert!(doc.depth(b.chain) <= text.len(), "{name}: depth");
                }
                for b in &doc.blocks {
                    assert!(text.get(b.range.clone()).is_some(), "{name}");
                }
                (calls, Some(doc))
            }
            Err(e) => {
                assert!(cancelled, "{name}: expected a parse, got {e:?}");
                assert_eq!(e, MdStop::Cancelled, "{name}");
                assert_eq!(
                    calls,
                    limits.calls + 1,
                    "{name}: stops at the first call over"
                );
                (calls, None)
            }
        }
    }

    #[test]
    fn hostile_tables_at_the_side_cap() {
        let _heavy = heavy();
        let n = MAX_MARKDOWN_SIDE_BYTES;
        let wide = |k: usize| format!("{}\n{}\n", "|a".repeat(k), "|-".repeat(k));
        // `true`: the shipped budget cancels it. Every table above about 17 calls
        // per KiB does.
        let cases = [
            // GHSA-7f8r: escaped pipes in a cell.
            (
                "escaped pipes in one cell",
                head_rep("|a|\n|-|\n|", "\\|", n),
                false,
            ),
            (
                "escaped pipes in rows",
                head_rep("|a|b|\n|-|-|\n", "|x\\|y\\|z|w|\n", n),
                false,
            ),
            (
                "many pipes in one row",
                head_rep("|a|\n|-|\n", "|", n),
                false,
            ),
            ("one wide row", head_rep("|a|b|\n|-|-|\n", "|x", n), false),
            ("plain rows", head_rep("|a|b|\n|-|-|\n", "|x|y|\n", n), true),
            ("3 columns, rows of x", short_row_table(n), true),
            (
                "1000 columns, rows of |x",
                head_rep(&wide(1000), "|x\n", n),
                true,
            ),
            (
                "10 columns, rows of |x",
                head_rep(&wide(10), "|x\n", n),
                true,
            ),
            ("many small tables", rep("|a|\n|-|\n|b|\n\n", n), false),
        ];
        for (name, text, cancelled) in &cases {
            hostile(name, text, *cancelled);
        }
    }

    #[test]
    fn hostile_autolink_shapes_at_the_side_cap() {
        let _heavy = heavy();
        let n = MAX_MARKDOWN_SIDE_BYTES;
        // Autolink is off (GHSA-xg9p): these are plain text.
        let cases = [
            ("angle autolinks", rep("<http://a> ", n), false),
            (
                "bare www and http",
                rep("www.a.b http://c.d x@y.z ", n),
                false,
            ),
            ("angle brackets", rep("<", n), false),
            ("html tags", rep("<a>", n), false),
            ("open comments", rep("<!--", n), false),
        ];
        for (name, text, cancelled) in &cases {
            hostile(name, text, *cancelled);
        }
    }

    #[test]
    fn hostile_nested_emphasis_at_the_side_cap() {
        let _heavy = heavy();
        let n = MAX_MARKDOWN_SIDE_BYTES;
        let nest = |open: &str, close: &str| {
            let k = n / (open.len() + close.len());
            let mut s = open.repeat(k) + &close.repeat(k);
            s.extend(std::iter::repeat_n(' ', n - s.len()));
            s
        };
        let cases = [
            ("nested emphasis", nest("*a ", "a* "), false),
            ("nested strong", nest("**a ", "a** "), false),
            ("nested images", nest("![a ", "](b) "), false),
            ("nested brackets", nest("[", "]"), false),
            ("star underscore", rep("*_", n), true),
            ("emphasis pairs", rep("*a* ", n), true),
            ("open links", rep("[a](", n), false),
        ];
        for (name, text, cancelled) in &cases {
            hostile(name, text, *cancelled);
        }
    }

    #[test]
    fn hostile_quotes_and_lists_at_the_side_cap() {
        let _heavy = heavy();
        let n = MAX_MARKDOWN_SIDE_BYTES;
        let grow = {
            let mut s = String::new();
            let mut i = 0;
            while s.len() < n {
                s.push_str(&" ".repeat(i % 4000));
                s.push_str("- x\n");
                i += 2;
            }
            s.truncate(n);
            s
        };
        let lazy = head_rep(&">".repeat(n / 4), "\na\n", n);
        let cases = [
            ("quotes of >", rep(">", n), true),
            ("quotes of > and a space", rep("> ", n), false),
            ("quote lines", rep("> a\n", n), false),
            (
                "1000 deep quote lines",
                rep(&format!("{}\n", ">".repeat(1000)), n),
                false,
            ),
            ("lazy continuation", lazy, true),
            ("quote then list", rep("> - ", n), false),
            ("list then quote", rep("- > ", n), false),
            ("lists of -", rep("- ", n), false),
            ("numbered lists", rep("1. ", n), false),
            ("indent that grows", grow, false),
            ("empty items", rep("-\n", n), true),
            ("footnote bodies", rep("[^a]: ", n), false),
        ];
        for (name, text, cancelled) in &cases {
            hostile(name, text, *cancelled);
        }
    }

    /// F1 of the review of M3.1: a lazy continuation line is a block with all
    /// the containers of the first line. At the side cap that is 60,000 quotes
    /// and about 66,000 blocks, which is 4 billion names if each block copies
    /// them. The walk makes one node for each quote.
    #[test]
    fn hostile_lazy_link_definitions_at_the_side_cap() {
        let _heavy = heavy();
        let n = MAX_MARKDOWN_SIDE_BYTES;
        let text = head_rep(&("> ".repeat(60_000) + "[a]:b\n"), "[a]:b\n", n);
        let (_, doc) = hostile("lazy link definitions", &text, false);
        let doc = doc.expect("parses under the shipped budget");
        assert!(doc.blocks.len() > 60_000, "{} blocks", doc.blocks.len());
        assert_eq!(doc.chains.len(), 60_000);
        assert!(doc.chains.len() <= text.len());
    }

    #[test]
    fn hostile_references_and_short_lines_at_the_side_cap() {
        let _heavy = heavy();
        let n = MAX_MARKDOWN_SIDE_BYTES;
        let defs = {
            let mut s = String::new();
            let mut i = 0;
            while s.len() < n {
                s.push_str(&format!("[a{i}]: /u\n"));
                i += 1;
            }
            s.truncate(n);
            s
        };
        let cases = [
            ("link definitions", defs, false),
            (
                "uses of one definition",
                head_rep("[a]: /u\n\n", "[a] ", n),
                false,
            ),
            (
                "footnote references",
                head_rep("[^a]: x\n\n", "[^a]", n),
                false,
            ),
            ("short lines", rep("a\n", n), true),
            ("CRLF short lines", rep("a\r\n", n), false),
            ("empty headings", rep("#\n", n), false),
            ("backticks", rep("`", n), false),
            ("one long line", rep("a", n), false),
            ("NUL bytes", "\0".repeat(n), false),
        ];
        for (name, text, cancelled) in &cases {
            hostile(name, text, *cancelled);
        }
    }

    #[test]
    fn two_parses_give_equal_output() {
        let spec = std::fs::read_to_string(repo_root().join(SPEC)).expect("reads the spec");
        let texts = [
            spec,
            "# A\r\n\r\n> q\r\n> r\r\n\r\n| a |\r\n|---|\r\n| b |\r\n".to_string(),
            "\u{feff}---\nx: y\n---\n[^1]: n\n\n[r]: /u\n\n```\ncode\n```\n".to_string(),
            short_row_table(8 * 1024),
            "> ".repeat(10_000),
        ];
        for t in &texts {
            let first = parse_markdown(t);
            assert!(first.is_ok(), "parses");
            assert_eq!(first, parse_markdown(t));
        }
    }
}
