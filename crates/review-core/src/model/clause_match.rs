//! Matching the clauses of two sides of a Markdown file (M3.2, Task 52; spike B).
//!
//! `match_clauses` pairs each clause of the base side with at most one clause of
//! the head side, and says which pass made the pair, how alike the two are, and
//! where the clause went. It is pure: no clock, no I/O, no recursion. The work is
//! counted in `Work`, and a pair of sides that needs more than its limit gives
//! `MatchStop::Budget` and no pairs at all.
//!
//! * **Sections.** Inside the matcher, a *section* is the run of clauses under
//!   one heading that opens a section (`heading_key`; the heading is the first
//!   clause of its section). Clauses before the first heading are the root
//!   section. The sections form a tree by the heading chain. A heading in a quote
//!   or a list opens nothing: it is a clause of the section around it. Sections
//!   are never output. The heading clause of a section pair is the pair that
//!   shows a renamed or a moved heading.
//! * **Passes, in order** (spike B, question 2). Each pairs only clauses that no
//!   earlier pass paired, and a clause is in at most one pair.
//!   1. `SectionExact`: sections whose subtree hash is equal (SHA-256 over the
//!      heading key, the kind and text digest of each clause in order, and the
//!      hashes of the child sections), largest first. The section on the same
//!      path first, else the one the hash is unique for on both sides. A pair
//!      claims the whole subtree: the headings and the clauses, in order. When
//!      more than one section of that hash and path stands on either side of the
//!      file (counted before any pair is made, so a section that an earlier pair
//!      claimed still counts), the order alone pairs them, and every pair of the
//!      subtree is `ambiguous`.
//!   2. `BlockExact`: equal kind and text digest, on the same path in document
//!      order (`ambiguous` when a path has more than one such clause on either
//!      side), then unique among the clauses that this same-path pass left: one
//!      is left on each side, though the text may be elsewhere in the file.
//!   3. Section correspondence: sections that share exact pairs (at least half of
//!      the smaller section; on a tie the same path first), then the same path in
//!      order, then two sections not yet paired through their paired children (at
//!      least half of the smaller number of children of the two, whether or not
//!      the sections have clauses of their own; at most 8 rounds). The two roots
//!      always correspond. The heading
//!      clauses of corresponding sections pair here: `BlockExact` when the text
//!      is equal, else `BlockSimilar` with the Dice score of the words, whatever
//!      it is. A heading is never paired by its words alone.
//!   4. `BlockExact` again, for the duplicates left: inside corresponding
//!      sections in order, then by document order and `ambiguous`.
//!   5. `Label`: a paragraph with a bold lead-in or a table row with a first cell
//!      that is unique on both sides inside a pair of corresponding sections, with
//!      Dice 0.15 or more.
//!   6. `BlockSimilar`: Dice 0.5 or more, first inside corresponding sections (all
//!      pairs when there are at most 1,024 for a section pair, else a window of 4
//!      each side by relative rank), then across sections (an index of words with
//!      at most 32 postings, the 6 clauses that share most words, and the window).
//!      Candidates are taken by score, then the same section, then the nearer
//!      position, then the lower indices: a total order.
//!   7. Relations. A pair whose sections do not correspond is `Moved`. Inside one
//!      pair of sections, the pairs off the longest increasing run are
//!      `Reordered`. A heading pair is `Moved` when the parents of its sections do
//!      not correspond, and `Reordered` off the longest run of its siblings.
//! * **Kind gate.** Paragraph, HTML block, link definition and code block are one
//!   class. A table row pairs with a table row, front matter with front matter, a
//!   heading with a heading.
//! * **Score.** `score_milli` is 1000 for a pair of equal text digests, and else
//!   the Dice score of the lower-cased Unicode words as sets, in thousandths,
//!   rounded, at most 999: a score of 1000 means the text is equal (the verifier of
//!   M3.2 checks it). Above 128 distinct words a set is its 128 smallest hashes and
//!   the score is estimated from the 128 smallest of the union (bottom-k), which
//!   costs at most 128 steps for a pair of clauses of any size. A clause with no
//!   words has no evidence: two such clauses pair only when their text is equal.
//! * **Work (I5).** Every step that is not one step for each clause of the input
//!   ticks `Work`. The equal clauses of a section or a text wait in a queue, so
//!   that finding the next free one is one pop and a pair that is already claimed
//!   is never scanned again (spike B found two quadratic scans there). Sorts tick
//!   `n log n`. A `HashMap` is only looked up, never iterated.
//!
//! The matcher says nothing about meaning (P3): a pair is a statement about text.
//! A pair of unrelated clauses is a wrong match and a miss is a removed clause and
//! an added one; the first is the dearer error, and the thresholds lean to the second.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, HashMap, VecDeque};

use sha2::{Digest, Sha256};
use unicode_segmentation::UnicodeSegmentation;

use super::clauses::{Clause, heading_key, normalized};
use super::markdown::BlockKind;

/// The most units of work for the matching of one file pair.
pub(crate) const MAX_FILE_PAIR_WORK: u64 = 64 << 20;

/// The most units of work for all file pairs of one model.
pub(crate) const MAX_MODEL_WORK: u64 = 256 << 20;

/// The least Dice score, in thousandths, of a pair of similar clauses.
const THRESHOLD_MILLI: u16 = 500;

/// The least Dice score of two clauses with the same label.
const LABEL_MILLI: u16 = 150;

/// The most distinct words of a clause that a score reads: its smallest hashes.
const SKETCH: usize = 128;

/// A word that is in more clauses than this is not looked up in the index.
const MAX_POSTINGS: usize = 32;

/// The clauses an index lookup gives for one head clause.
const INDEX_CANDIDATES: usize = 6;

/// Each side of the window: the clauses of the same relative rank, and this many
/// on each side of it.
const WINDOW: usize = 4;

/// A pair of sections with this many pairs of clauses or fewer is scored in full.
const ALL_PAIRS: usize = 1024;

/// The rounds of the rule that pairs a section through its children.
const ROUNDS: usize = 8;

/// The longest label: bytes of a lead-in, and of a first cell.
const MAX_LEAD_IN: usize = 80;
const MAX_CELL: usize = 60;

/// "No section", "no clause".
const NONE: usize = usize::MAX;

/// The counter of the work of one matching, or of all the matchings of a model.
/// The caller makes one for each file pair, with `Work::pair` on the model's, and
/// adds what it spent with `charge`. A counter that has tripped stays tripped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Work {
    /// Units spent. It saturates, and it passes `limit` by the tick that trips.
    pub used: u64,
    pub limit: u64,
}

/// Why `match_clauses` has no pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatchStop {
    /// The work passed the limit.
    Budget,
}

impl Work {
    pub(crate) fn new(limit: u64) -> Work {
        Work { used: 0, limit }
    }

    /// Spend `n` units. `Err` once more have been spent than the limit.
    pub(crate) fn tick(&mut self, n: u64) -> Result<(), MatchStop> {
        self.used = self.used.saturating_add(n);
        if self.used > self.limit {
            Err(MatchStop::Budget)
        } else {
            Ok(())
        }
    }

    /// The counter for one file pair, to be charged to `self`, the counter of the
    /// model: the limit of a pair, or what is left of the model's, if that is less.
    pub(crate) fn pair(&self) -> Work {
        Work::new(MAX_FILE_PAIR_WORK.min(self.limit.saturating_sub(self.used)))
    }

    /// Add the work of a pair, tripped or not. `Err` if that passes the limit.
    pub(crate) fn charge(&mut self, pair: &Work) -> Result<(), MatchStop> {
        self.tick(pair.used)
    }
}

/// One side of a file pair, as `clauses_of` made it from `text`. The matcher
/// reads the text and the clauses only.
pub(crate) struct SideInput<'a> {
    pub clauses: &'a [Clause],
    pub text: &'a str,
}

/// Which pass made a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Via {
    /// The section, with everything in it, is equal on both sides, except the
    /// marks of its heading (its level, or setext against ATX style).
    SectionExact,
    /// The kind and the text are equal, or a heading of equal text in a section
    /// that corresponds.
    BlockExact,
    /// The same bold lead-in or first cell of a row, unique in the section pair.
    Label,
    /// The words are alike (Dice 0.5), or a heading in a section that corresponds.
    BlockSimilar,
}

/// Where a paired clause went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Relation {
    InPlace,
    /// In a section that does not correspond to the one it was in; for a
    /// heading, under a parent that does not correspond.
    Moved,
    /// In the corresponding section, off the longest run of clauses that kept
    /// their order.
    Reordered,
}

/// A base clause and a head clause that are the same clause, as indices into the
/// two `clauses` slices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pair {
    pub base: usize,
    pub head: usize,
    pub via: Via,
    /// 1000 exactly when `text_equal`, else the Dice score, at most 999.
    pub score_milli: u16,
    /// The normalized texts are equal (equal `text_digest`).
    pub text_equal: bool,
    pub relation: Relation,
    /// Paired by order among equal clauses (or equal sections) that nothing
    /// told apart: the same kind and text digest, on one path, with more than
    /// one on either side (for sections: the same subtree hash and path); or the
    /// duplicates that the last exact pass pairs by document order. The leftovers
    /// that two earlier passes pair inside corresponding sections are not flagged
    /// (#177). It is on a `block_exact` pair or a `section_exact` pair.
    pub ambiguous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Matching {
    /// Sorted by head index, then base index.
    pub pairs: Vec<Pair>,
}

// ---- words and scores --------------------------------------------------------

/// The distinct lower-cased words of a text, as sorted hashes: at most `SKETCH`
/// of them, the smallest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tokens {
    pub set: Vec<u64>,
    /// There were more than `SKETCH` words and `set` is the smallest of them.
    pub sketched: bool,
}

/// FNV-1a with a finalizer, so that short words spread. A hash of text that is
/// compared and never trusted: a collision makes one score a little wrong.
fn h64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^ (h >> 33)
}

fn mix(a: u64, b: u64) -> u64 {
    let mut h = a ^ b.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h = h.rotate_left(27).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

/// The first 8 bytes of a digest, as a number.
fn head_u64(d: &[u8; 32]) -> u64 {
    let [a, b, c, e, f, g, h, i, ..] = *d;
    u64::from_le_bytes([a, b, c, e, f, g, h, i])
}

/// `floor(log2 n) + 1`, and 0 for 0.
fn lg(n: usize) -> u64 {
    u64::from(usize::BITS - n.leading_zeros())
}

/// The work of sorting `n` items.
fn sort_cost(n: usize) -> u64 {
    (n as u64).saturating_mul(lg(n))
}

/// The words of `source` and what it cost: the bytes read and the sort.
fn tokenize(source: &str) -> (Tokens, u64) {
    let mut set: Vec<u64> = source
        .unicode_words()
        .map(|w| h64(w.to_lowercase().as_bytes()))
        .collect();
    let cost = (source.len() as u64).saturating_add(sort_cost(set.len())) + 1;
    set.sort_unstable();
    set.dedup();
    let sketched = set.len() > SKETCH;
    set.truncate(SKETCH);
    (Tokens { set, sketched }, cost)
}

#[cfg(test)]
pub(crate) fn tokens(source: &str) -> Tokens {
    tokenize(source).0
}

/// The Dice score of two token sets in thousandths, rounded, and the steps it
/// took. With a sketch on either side it is estimated from the smallest 128
/// hashes of the union, `2 * both / (taken + both)`, which is the exact score when
/// no set is cut. No words on a side is a score of 0.
pub(crate) fn dice_milli(a: &Tokens, b: &Tokens) -> (u16, u64) {
    if a.set.is_empty() || b.set.is_empty() {
        return (0, 1);
    }
    let limit = if a.sketched || b.sketched {
        SKETCH
    } else {
        usize::MAX
    };
    let (mut i, mut j, mut taken, mut both) = (0usize, 0usize, 0u64, 0u64);
    while taken < limit as u64 {
        match (a.set.get(i), b.set.get(j)) {
            (Some(x), Some(y)) => match x.cmp(y) {
                Ordering::Equal => {
                    both += 1;
                    i += 1;
                    j += 1;
                }
                Ordering::Less => i += 1,
                Ordering::Greater => j += 1,
            },
            (Some(_), None) => i += 1,
            (None, Some(_)) => j += 1,
            (None, None) => break,
        }
        taken += 1;
    }
    let size = taken + both;
    let milli = (4000 * both + size) / (2 * size);
    (u16::try_from(milli).unwrap_or(1000), taken + 1)
}

/// Which elements of `seq` stay on a longest strictly increasing run (patience
/// sorting, O(n log n)). The run is the one that ends with the last of the
/// shortest tails, so it is the same for the same input.
pub(crate) fn lis_keep(seq: &[usize]) -> Vec<bool> {
    let mut tails: Vec<usize> = Vec::new();
    let mut prev = vec![NONE; seq.len()];
    for (i, &v) in seq.iter().enumerate() {
        let pos = tails.partition_point(|&t| seq.get(t).is_some_and(|&x| x < v));
        if let Some(&before) = pos.checked_sub(1).and_then(|k| tails.get(k))
            && let Some(slot) = prev.get_mut(i)
        {
            *slot = before;
        }
        match tails.get_mut(pos) {
            Some(t) => *t = i,
            None => tails.push(i),
        }
    }
    let mut keep = vec![false; seq.len()];
    let mut at = tails.last().copied().unwrap_or(NONE);
    while at != NONE {
        if let Some(k) = keep.get_mut(at) {
            *k = true;
        }
        at = prev.get(at).copied().unwrap_or(NONE);
    }
    keep
}

/// Paragraph, HTML block, link definition and code block are one class of text.
/// The verifier reads the rule from here (`graph_match`), so the matcher and the
/// check cannot disagree.
pub(crate) fn kinds_pair(a: BlockKind, b: BlockKind) -> bool {
    let text_like = |k| {
        matches!(
            k,
            BlockKind::Paragraph
                | BlockKind::HtmlBlock
                | BlockKind::LinkDefinition
                | BlockKind::CodeBlock
        )
    };
    a == b || (text_like(a) && text_like(b))
}

// ---- the sections of a side --------------------------------------------------

struct Section {
    /// `NONE` for the root.
    parent: usize,
    /// The clause of the heading, `None` for the root.
    heading: Option<usize>,
    /// The digest of the heading text, zero for the root.
    key: [u8; 32],
    /// A hash of the keys from the root to this section.
    path: u64,
    /// The clauses of the section that are not its heading, in order.
    body: Vec<usize>,
    children: Vec<usize>,
    /// Over the key, the body and the hashes of the children.
    hash: [u8; 32],
    /// The clauses in the subtree, the headings too.
    size: usize,
}

struct Side {
    /// In document order, a parent before its children: the root is 0.
    sections: Vec<Section>,
    /// The section of each clause; for a heading that opens one, its own.
    section_of: Vec<usize>,
}

impl Side {
    fn opens(&self, clause: usize) -> bool {
        self.section_of
            .get(clause)
            .and_then(|&s| self.sections.get(s))
            .is_some_and(|s| s.heading == Some(clause))
    }
}

fn build(input: &SideInput<'_>, work: &mut Work) -> Result<Side, MatchStop> {
    work.tick(input.clauses.len() as u64 + 1)?;
    let mut sections = vec![Section {
        parent: NONE,
        heading: None,
        key: [0; 32],
        path: 0,
        body: Vec::new(),
        children: Vec::new(),
        hash: [0; 32],
        size: 0,
    }];
    let mut section_of = Vec::with_capacity(input.clauses.len());
    // The sections open now, the root first: strictly rising levels.
    let mut open = vec![0usize];
    for (i, c) in input.clauses.iter().enumerate() {
        let Some(key) = heading_key(input.text, c) else {
            let s = open.last().copied().unwrap_or(0);
            if let Some(sec) = sections.get_mut(s) {
                sec.body.push(i);
            }
            section_of.push(s);
            continue;
        };
        work.tick(c.range.end.saturating_sub(c.range.start) as u64)?;
        // The chain of a heading holds its ancestors: the root and that many.
        open.truncate(c.heading_chain.len().saturating_add(1).max(1));
        let parent = open.last().copied().unwrap_or(0);
        let id = sections.len();
        let path = mix(sections.get(parent).map_or(0, |p| p.path), head_u64(&key));
        sections.push(Section {
            parent,
            heading: Some(i),
            key,
            path,
            body: Vec::new(),
            children: Vec::new(),
            hash: [0; 32],
            size: 0,
        });
        if let Some(p) = sections.get_mut(parent) {
            p.children.push(id);
        }
        open.push(id);
        section_of.push(id);
    }
    // Children come after their parent, so the subtree hashes go backwards.
    for i in (0..sections.len()).rev() {
        let (hash, size) = {
            let s = &sections[i];
            work.tick((s.body.len() + s.children.len()) as u64 + 1)?;
            let mut sha = Sha256::new();
            sha.update([u8::from(i != 0)]);
            sha.update(s.key);
            sha.update((s.body.len() as u64).to_le_bytes());
            for &b in &s.body {
                if let Some(c) = input.clauses.get(b) {
                    sha.update([c.kind as u8]);
                    sha.update(c.text_digest);
                }
            }
            sha.update((s.children.len() as u64).to_le_bytes());
            let mut size = usize::from(s.heading.is_some()) + s.body.len();
            for &ch in &s.children {
                if let Some(c) = sections.get(ch) {
                    sha.update(c.hash);
                    size = size.saturating_add(c.size);
                }
            }
            (<[u8; 32]>::from(sha.finalize()), size)
        };
        sections[i].hash = hash;
        sections[i].size = size;
    }
    Ok(Side {
        sections,
        section_of,
    })
}

// ---- the state of one matching -----------------------------------------------

/// What does not change.
struct Cx<'a> {
    b: &'a SideInput<'a>,
    h: &'a SideInput<'a>,
    bs: Side,
    hs: Side,
}

/// What the passes build.
struct State {
    bclaim: Vec<bool>,
    hclaim: Vec<bool>,
    /// The head section of each base section, or `NONE`; and the reverse.
    bsec: Vec<usize>,
    hsec: Vec<usize>,
    /// The pairs of sections, in the order they were made.
    sec_pairs: Vec<(usize, usize)>,
    pairs: Vec<Pair>,
}

impl State {
    fn new(cx: &Cx<'_>) -> State {
        State {
            bclaim: vec![false; cx.b.clauses.len()],
            hclaim: vec![false; cx.h.clauses.len()],
            bsec: vec![NONE; cx.bs.sections.len()],
            hsec: vec![NONE; cx.hs.sections.len()],
            sec_pairs: Vec::new(),
            pairs: Vec::new(),
        }
    }

    fn free(&self, b: usize, h: usize) -> bool {
        !self.bclaim.get(b).copied().unwrap_or(true) && !self.hclaim.get(h).copied().unwrap_or(true)
    }

    /// Pair two clauses that are free. The score of a pair of equal text is 1000
    /// and no other score is; `score` is the Dice score of the words.
    fn claim(&mut self, cx: &Cx<'_>, b: usize, h: usize, via: Via, score: u16, ambiguous: bool) {
        let text_equal = match (cx.b.clauses.get(b), cx.h.clauses.get(h)) {
            (Some(x), Some(y)) => x.text_digest == y.text_digest,
            _ => false,
        };
        if let Some(f) = self.bclaim.get_mut(b) {
            *f = true;
        }
        if let Some(f) = self.hclaim.get_mut(h) {
            *f = true;
        }
        self.pairs.push(Pair {
            base: b,
            head: h,
            via,
            score_milli: if text_equal { 1000 } else { score.min(999) },
            text_equal,
            relation: Relation::InPlace,
            ambiguous,
        });
    }

    fn pair_sections(&mut self, a: usize, b: usize) {
        if let (Some(x), Some(y)) = (self.bsec.get_mut(a), self.hsec.get_mut(b)) {
            *x = b;
            *y = a;
            self.sec_pairs.push((a, b));
        }
    }
}

fn source<'a>(input: &SideInput<'a>, i: usize) -> &'a str {
    input
        .clauses
        .get(i)
        .and_then(|c| input.text.get(c.range.clone()))
        .unwrap_or("")
}

fn digest_equal(cx: &Cx<'_>, b: usize, h: usize) -> bool {
    match (cx.b.clauses.get(b), cx.h.clauses.get(h)) {
        (Some(x), Some(y)) => x.text_digest == y.text_digest,
        _ => false,
    }
}

/// Pair the heading clauses `b` and `h` of two sections that correspond, when
/// both are free. `via` is fixed for a section that is equal as a whole; else it
/// is `BlockExact` for a heading of equal text and `BlockSimilar` for another one.
fn pair_headings(
    cx: &Cx<'_>,
    st: &mut State,
    work: &mut Work,
    b: usize,
    h: usize,
    via: Option<Via>,
    ambiguous: bool,
) -> Result<(), MatchStop> {
    if !st.free(b, h) {
        return Ok(());
    }
    let equal = digest_equal(cx, b, h);
    let score = if equal {
        1000
    } else {
        let (x, cost_b) = tokenize(source(cx.b, b));
        let (y, cost_h) = tokenize(source(cx.h, h));
        let (score, steps) = dice_milli(&x, &y);
        work.tick(cost_b.saturating_add(cost_h).saturating_add(steps))?;
        score
    };
    let via = via.unwrap_or(if equal {
        Via::BlockExact
    } else {
        Via::BlockSimilar
    });
    st.claim(cx, b, h, via, score, ambiguous);
    Ok(())
}

// ---- P0: sections that are equal as a whole -----------------------------------

fn section_exact(cx: &Cx<'_>, st: &mut State, work: &mut Work) -> Result<(), MatchStop> {
    let (bs, hs) = (&cx.bs, &cx.hs);
    // The head sections of each (hash, path) wait in a queue in document order:
    // the next free one is a pop, however many are equal.
    let mut queue: BTreeMap<([u8; 32], u64), VecDeque<usize>> = BTreeMap::new();
    let mut head_count: BTreeMap<[u8; 32], (usize, usize)> = BTreeMap::new();
    let mut base_count: BTreeMap<[u8; 32], usize> = BTreeMap::new();
    // How many sections of one hash and path wait on the base and the head side:
    // more than one on either side and only the order tells them apart.
    let mut by_path: BTreeMap<([u8; 32], u64), (usize, usize)> = BTreeMap::new();
    work.tick(sort_cost(hs.sections.len()) + sort_cost(bs.sections.len()))?;
    for (i, s) in hs.sections.iter().enumerate() {
        if s.size == 0 {
            continue;
        }
        queue.entry((s.hash, s.path)).or_default().push_back(i);
        by_path.entry((s.hash, s.path)).or_default().1 += 1;
        head_count.entry(s.hash).or_insert((0, i)).0 += 1;
    }
    for s in bs.sections.iter().filter(|s| s.size > 0) {
        *base_count.entry(s.hash).or_default() += 1;
        by_path.entry((s.hash, s.path)).or_default().0 += 1;
    }
    let mut order: Vec<usize> = (0..bs.sections.len())
        .filter(|&i| bs.sections.get(i).is_some_and(|s| s.size > 0))
        .collect();
    work.tick(sort_cost(order.len()))?;
    order.sort_unstable_by_key(|&i| (Reverse(bs.sections.get(i).map_or(0, |s| s.size)), i));
    for s in order {
        work.tick(1)?;
        if st.bsec.get(s).copied().unwrap_or(NONE) != NONE {
            continue;
        }
        let Some(sec) = bs.sections.get(s) else {
            continue;
        };
        let mut pick = None;
        let mut several = false;
        if let Some(q) = queue.get_mut(&(sec.hash, sec.path)) {
            while let Some(t) = q.pop_front() {
                work.tick(1)?;
                if st.hsec.get(t).copied().unwrap_or(NONE) == NONE {
                    pick = Some(t);
                    several = by_path
                        .get(&(sec.hash, sec.path))
                        .is_some_and(|&(nb, nh)| nb > 1 || nh > 1);
                    break;
                }
            }
        }
        if pick.is_none()
            && base_count.get(&sec.hash) == Some(&1)
            && let Some(&(1, t)) = head_count.get(&sec.hash)
            && st.hsec.get(t).copied().unwrap_or(NONE) == NONE
        {
            pick = Some(t);
        }
        let Some(t) = pick else { continue };
        claim_subtree(cx, st, work, s, t, several)?;
    }
    Ok(())
}

/// Pair the section `a` and `b`, which have an equal hash, and everything under
/// them: headings, clauses and child sections, in order. A stack, not recursion.
/// `ambiguous` is for every pair of the subtree.
fn claim_subtree(
    cx: &Cx<'_>,
    st: &mut State,
    work: &mut Work,
    a: usize,
    b: usize,
    ambiguous: bool,
) -> Result<(), MatchStop> {
    let (bs, hs) = (&cx.bs, &cx.hs);
    let mut stack = vec![(a, b)];
    while let Some((x, y)) = stack.pop() {
        let (Some(sx), Some(sy)) = (bs.sections.get(x), hs.sections.get(y)) else {
            continue;
        };
        work.tick((sx.body.len() + sx.children.len()) as u64 + 1)?;
        if st.bsec.get(x).copied().unwrap_or(NONE) != NONE
            || st.hsec.get(y).copied().unwrap_or(NONE) != NONE
        {
            continue;
        }
        st.pair_sections(x, y);
        if let (Some(p), Some(q)) = (sx.heading, sy.heading) {
            pair_headings(cx, st, work, p, q, Some(Via::SectionExact), ambiguous)?;
        }
        for (&p, &q) in sx.body.iter().zip(&sy.body) {
            if st.free(p, q) && digest_equal(cx, p, q) {
                st.claim(cx, p, q, Via::SectionExact, 1000, ambiguous);
            }
        }
        stack.extend(sx.children.iter().copied().zip(sy.children.iter().copied()));
    }
    Ok(())
}

// ---- P1: clauses with equal text ---------------------------------------------

/// The clauses of equal kind and text that are left over after pairing those on
/// the same path and the unique ones: not one each side.
type Duplicates = Vec<(Vec<usize>, Vec<usize>)>;

/// The base and the head clauses of each kind and text digest.
type Groups = BTreeMap<(BlockKind, [u8; 32]), (Vec<usize>, Vec<usize>)>;

/// The pairs of sections that share clauses, with the number of pairs shared.
type Votes = BTreeMap<(usize, usize), u32>;

/// Votes, best first.
type Ranked = Vec<((usize, usize), u32)>;

fn exact_blocks(cx: &Cx<'_>, st: &mut State, work: &mut Work) -> Result<Duplicates, MatchStop> {
    let (bs, hs) = (&cx.bs, &cx.hs);
    let mut groups: Groups = BTreeMap::new();
    let n = cx.b.clauses.len() + cx.h.clauses.len();
    work.tick(n as u64 * lg(n))?;
    for (i, c) in cx.b.clauses.iter().enumerate() {
        if !st.bclaim[i] && !bs.opens(i) {
            groups.entry((c.kind, c.text_digest)).or_default().0.push(i);
        }
    }
    for (i, c) in cx.h.clauses.iter().enumerate() {
        if !st.hclaim[i] && !hs.opens(i) {
            groups.entry((c.kind, c.text_digest)).or_default().1.push(i);
        }
    }
    let path_of = |side: &Side, i: usize| {
        side.section_of
            .get(i)
            .and_then(|&s| side.sections.get(s))
            .map_or(0, |s| s.path)
    };
    let mut rem = Vec::new();
    for (_, (bl, hl)) in groups {
        if bl.is_empty() || hl.is_empty() {
            continue;
        }
        work.tick(sort_cost(bl.len()) + sort_cost(hl.len()))?;
        let mut bp: Vec<(u64, usize)> = bl.iter().map(|&i| (path_of(bs, i), i)).collect();
        let mut hp: Vec<(u64, usize)> = hl.iter().map(|&i| (path_of(hs, i), i)).collect();
        bp.sort_unstable();
        hp.sort_unstable();
        // The same path, in document order: both lists are sorted by path.
        let (mut i, mut j) = (0, 0);
        let (mut rb, mut rh) = (Vec::new(), Vec::new());
        while let (Some(&(pb, x)), Some(&(ph, y))) = (bp.get(i), hp.get(j)) {
            match pb.cmp(&ph) {
                Ordering::Equal => {
                    // The clauses of this path: a run on each side. With more
                    // than one on either side, nothing tells the pairs apart.
                    let nb = bp.iter().skip(i).take_while(|p| p.0 == pb).count();
                    let nh = hp.iter().skip(j).take_while(|p| p.0 == ph).count();
                    let several = nb > 1 || nh > 1;
                    let both = nb.min(nh);
                    let (rb_run, rh_run) = (
                        bp.get(i..i + nb).unwrap_or_default(),
                        hp.get(j..j + nh).unwrap_or_default(),
                    );
                    for (&(_, x), &(_, y)) in rb_run.iter().zip(rh_run) {
                        st.claim(cx, x, y, Via::BlockExact, 1000, several);
                    }
                    rb.extend(rb_run.iter().skip(both).map(|p| p.1));
                    rh.extend(rh_run.iter().skip(both).map(|p| p.1));
                    i += nb;
                    j += nh;
                }
                Ordering::Less => {
                    rb.push(x);
                    i += 1;
                }
                Ordering::Greater => {
                    rh.push(y);
                    j += 1;
                }
            }
        }
        rb.extend(bp.iter().skip(i).map(|p| p.1));
        rh.extend(hp.iter().skip(j).map(|p| p.1));
        rb.sort_unstable();
        rh.sort_unstable();
        match (rb.as_slice(), rh.as_slice()) {
            ([], _) | (_, []) => {}
            // One left on each side: unique among what the same-path pass left,
            // though the text may be in other places of the file (F5).
            (&[x], &[y]) => st.claim(cx, x, y, Via::BlockExact, 1000, false),
            _ => rem.push((rb, rh)),
        }
    }
    Ok(rem)
}

/// The duplicates left: pair inside corresponding sections, in order, then the
/// rest by document order, flagged `ambiguous`.
fn exact_duplicates(
    cx: &Cx<'_>,
    st: &mut State,
    work: &mut Work,
    rem: Duplicates,
) -> Result<(), MatchStop> {
    for (rb, rh) in rem {
        work.tick(sort_cost(rb.len() + rh.len()) + 1)?;
        let mut by_section: BTreeMap<usize, VecDeque<usize>> = BTreeMap::new();
        for &y in &rh {
            let s = cx.hs.section_of.get(y).copied().unwrap_or(NONE);
            by_section.entry(s).or_default().push_back(y);
        }
        let mut left = Vec::new();
        for &x in &rb {
            let t = cx
                .bs
                .section_of
                .get(x)
                .and_then(|&s| st.bsec.get(s))
                .copied()
                .unwrap_or(NONE);
            match by_section.get_mut(&t).and_then(VecDeque::pop_front) {
                Some(y) => st.claim(cx, x, y, Via::BlockExact, 1000, false),
                None => left.push(x),
            }
        }
        let mut rest: Vec<usize> = by_section.into_values().flatten().collect();
        rest.sort_unstable();
        for (&x, &y) in left.iter().zip(&rest) {
            st.claim(cx, x, y, Via::BlockExact, 1000, true);
        }
    }
    Ok(())
}

// ---- S: sections that correspond ---------------------------------------------

/// Sections by the votes of their pairs of clauses, best first: more votes, then
/// the same path, then the lower indices.
fn ranked(cx: &Cx<'_>, votes: Votes, work: &mut Work) -> Result<Ranked, MatchStop> {
    let mut v: Ranked = votes.into_iter().collect();
    work.tick(sort_cost(v.len()))?;
    let same_path = |a: usize, b: usize| matches!((cx.bs.sections.get(a), cx.hs.sections.get(b)), (Some(x), Some(y)) if x.path == y.path);
    v.sort_unstable_by_key(|&((a, b), c)| (Reverse(c), Reverse(same_path(a, b)), a, b));
    Ok(v)
}

fn sections_correspond(cx: &Cx<'_>, st: &mut State, work: &mut Work) -> Result<(), MatchStop> {
    let (bs, hs) = (&cx.bs, &cx.hs);
    // The two roots are always a pair: what comes before the first heading.
    if st.bsec.first() == Some(&NONE) && st.hsec.first() == Some(&NONE) {
        st.pair_sections(0, 0);
    }
    // Votes: the pairs of clauses two unpaired sections share.
    work.tick(st.pairs.len() as u64 + 1)?;
    let mut votes: Votes = BTreeMap::new();
    for p in &st.pairs {
        let a = bs.section_of.get(p.base).copied().unwrap_or(NONE);
        let b = hs.section_of.get(p.head).copied().unwrap_or(NONE);
        if st.bsec.get(a) == Some(&NONE) && st.hsec.get(b) == Some(&NONE) {
            *votes.entry((a, b)).or_default() += 1;
        }
    }
    for ((a, b), c) in ranked(cx, votes, work)? {
        if st.bsec.get(a) != Some(&NONE) || st.hsec.get(b) != Some(&NONE) {
            continue;
        }
        let small = match (bs.sections.get(a), hs.sections.get(b)) {
            (Some(x), Some(y)) => x.body.len().min(y.body.len()),
            _ => continue,
        };
        // At least half of the smaller section.
        if u64::from(c) * 2 >= small.max(1) as u64 {
            st.pair_sections(a, b);
        }
    }
    // The same path, in order.
    work.tick(sort_cost(hs.sections.len()) + sort_cost(bs.sections.len()))?;
    let mut by_path: BTreeMap<u64, VecDeque<usize>> = BTreeMap::new();
    for (i, s) in hs.sections.iter().enumerate().skip(1) {
        if st.hsec.get(i) == Some(&NONE) {
            by_path.entry(s.path).or_default().push_back(i);
        }
    }
    for (a, s) in bs.sections.iter().enumerate().skip(1) {
        if st.bsec.get(a) != Some(&NONE) {
            continue;
        }
        if let Some(b) = by_path.get_mut(&s.path).and_then(VecDeque::pop_front) {
            st.pair_sections(a, b);
        }
    }
    // Two sections not yet paired, through their paired children: at least half
    // of the smaller number of children, whether or not they have clauses.
    for _ in 0..ROUNDS {
        work.tick(st.sec_pairs.len() as u64 + 1)?;
        let mut votes: Votes = BTreeMap::new();
        for &(a, b) in &st.sec_pairs {
            let pa = bs.sections.get(a).map_or(NONE, |s| s.parent);
            let pb = hs.sections.get(b).map_or(NONE, |s| s.parent);
            if st.bsec.get(pa) == Some(&NONE) && st.hsec.get(pb) == Some(&NONE) {
                *votes.entry((pa, pb)).or_default() += 1;
            }
        }
        if votes.is_empty() {
            break;
        }
        let mut changed = false;
        for ((a, b), c) in ranked(cx, votes, work)? {
            if st.bsec.get(a) != Some(&NONE) || st.hsec.get(b) != Some(&NONE) {
                continue;
            }
            let small = match (bs.sections.get(a), hs.sections.get(b)) {
                (Some(x), Some(y)) => x.children.len().min(y.children.len()),
                _ => continue,
            };
            if u64::from(c) * 2 >= small.max(1) as u64 {
                st.pair_sections(a, b);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // The headings of the sections that correspond.
    work.tick(st.sec_pairs.len() as u64 + 1)?;
    for (a, b) in st.sec_pairs.clone() {
        if let (Some(p), Some(q)) = (
            bs.sections.get(a).and_then(|s| s.heading),
            hs.sections.get(b).and_then(|s| s.heading),
        ) {
            pair_headings(cx, st, work, p, q, None, false)?;
        }
    }
    Ok(())
}

// ---- L and P2: labels and similar clauses ------------------------------------

/// The name of a clause: a bold lead-in of a paragraph, or the first cell of a
/// table row, normalized and hashed.
fn label(input: &SideInput<'_>, i: usize) -> Option<u64> {
    let c = input.clauses.get(i)?;
    let src = input.text.get(c.range.clone())?;
    let name = match c.kind {
        BlockKind::TableRow => {
            let cell = src.trim_start().trim_start_matches('|').split('|').next()?;
            let cell = normalized(cell);
            (cell.len() <= MAX_CELL).then_some(cell)?
        }
        BlockKind::Paragraph => {
            let rest = src.strip_prefix("**")?;
            let end = rest.find("**")?;
            (end <= MAX_LEAD_IN).then_some(normalized(rest.get(..end)?))?
        }
        _ => return None,
    };
    (!name.is_empty()).then(|| h64(name.as_bytes()))
}

/// The clauses that no pass has paired and that are not headings of a section,
/// in document order, and the words of each.
struct Leftover {
    clauses: Vec<usize>,
    /// By clause index; `None` for a clause that is not left over.
    tokens: Vec<Option<Tokens>>,
}

fn leftover(
    input: &SideInput<'_>,
    side: &Side,
    claimed: &[bool],
    work: &mut Work,
) -> Result<Leftover, MatchStop> {
    let mut clauses = Vec::new();
    let mut tokens: Vec<Option<Tokens>> = vec![None; input.clauses.len()];
    for i in 0..input.clauses.len() {
        if claimed.get(i).copied().unwrap_or(true) || side.opens(i) {
            continue;
        }
        let (t, cost) = tokenize(source(input, i));
        work.tick(cost)?;
        clauses.push(i);
        if let Some(slot) = tokens.get_mut(i) {
            *slot = Some(t);
        }
    }
    Ok(Leftover { clauses, tokens })
}

struct Candidate {
    score: u16,
    same_section: bool,
    distance: usize,
    base: usize,
    head: usize,
}

/// Score `b` against `h`, and keep the pair when it passes the kind gate and the
/// threshold.
fn consider(
    cx: &Cx<'_>,
    work: &mut Work,
    (bl, hl): (&Leftover, &Leftover),
    (b, h): (usize, usize),
    same_section: bool,
    out: &mut Vec<Candidate>,
) -> Result<(), MatchStop> {
    work.tick(1)?;
    let (Some(x), Some(y)) = (cx.b.clauses.get(b), cx.h.clauses.get(h)) else {
        return Ok(());
    };
    if !kinds_pair(x.kind, y.kind) {
        return Ok(());
    }
    let (Some(Some(tb)), Some(Some(th))) = (bl.tokens.get(b), hl.tokens.get(h)) else {
        return Ok(());
    };
    let (score, steps) = dice_milli(tb, th);
    work.tick(steps)?;
    if score >= THRESHOLD_MILLI {
        out.push(Candidate {
            score,
            same_section,
            distance: b.abs_diff(h),
            base: b,
            head: h,
        });
    }
    Ok(())
}

/// Take the candidates best first, each pair of free clauses once.
fn select(
    cx: &Cx<'_>,
    st: &mut State,
    work: &mut Work,
    mut cands: Vec<Candidate>,
) -> Result<(), MatchStop> {
    work.tick(sort_cost(cands.len()))?;
    cands.sort_unstable_by_key(|c| {
        (
            Reverse(c.score),
            Reverse(c.same_section),
            c.distance,
            c.base,
            c.head,
        )
    });
    for c in cands {
        if st.free(c.base, c.head) {
            st.claim(cx, c.base, c.head, Via::BlockSimilar, c.score, false);
        }
    }
    Ok(())
}

/// A lead-in or a first cell that one clause has on each side, inside a pair of
/// corresponding sections.
fn labels(
    cx: &Cx<'_>,
    st: &mut State,
    work: &mut Work,
    (bl, hl): (&Leftover, &Leftover),
) -> Result<(), MatchStop> {
    work.tick(
        (bl.clauses.len() + hl.clauses.len()) as u64
            + sort_cost(bl.clauses.len() + hl.clauses.len()),
    )?;
    let mut base: BTreeMap<(usize, u64), Vec<usize>> = BTreeMap::new();
    let mut head: BTreeMap<(usize, u64), Vec<usize>> = BTreeMap::new();
    for &i in &bl.clauses {
        let sec = cx
            .bs
            .section_of
            .get(i)
            .and_then(|&s| st.bsec.get(s))
            .copied()
            .unwrap_or(NONE);
        if sec == NONE || st.bclaim[i] {
            continue;
        }
        if let Some(l) = label(cx.b, i) {
            base.entry((sec, l)).or_default().push(i);
        }
    }
    for &i in &hl.clauses {
        let sec = cx.hs.section_of.get(i).copied().unwrap_or(NONE);
        if st.hclaim[i] {
            continue;
        }
        if let Some(l) = label(cx.h, i) {
            head.entry((sec, l)).or_default().push(i);
        }
    }
    for (key, xs) in &base {
        let (&[b], Some(&[h])) = (xs.as_slice(), head.get(key).map(Vec::as_slice)) else {
            continue;
        };
        let same_kind = matches!((cx.b.clauses.get(b), cx.h.clauses.get(h)), (Some(x), Some(y)) if x.kind == y.kind);
        if !same_kind || !st.free(b, h) {
            continue;
        }
        let (Some(Some(tb)), Some(Some(th))) = (bl.tokens.get(b), hl.tokens.get(h)) else {
            continue;
        };
        let (score, steps) = dice_milli(tb, th);
        work.tick(steps)?;
        if score >= LABEL_MILLI {
            st.claim(cx, b, h, Via::Label, score, false);
        }
    }
    Ok(())
}

/// Similar clauses inside two corresponding sections.
fn similar_in_sections(
    cx: &Cx<'_>,
    st: &mut State,
    work: &mut Work,
    lefts: (&Leftover, &Leftover),
) -> Result<(), MatchStop> {
    let (bl, hl) = lefts;
    let mut base: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut head: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    work.tick(sort_cost(bl.clauses.len() + hl.clauses.len()) + 1)?;
    for &i in bl.clauses.iter().filter(|&&i| !st.bclaim[i]) {
        base.entry(cx.bs.section_of.get(i).copied().unwrap_or(NONE))
            .or_default()
            .push(i);
    }
    for &i in hl.clauses.iter().filter(|&&i| !st.hclaim[i]) {
        head.entry(cx.hs.section_of.get(i).copied().unwrap_or(NONE))
            .or_default()
            .push(i);
    }
    let mut cands = Vec::new();
    for (s, xs) in &base {
        let t = st.bsec.get(*s).copied().unwrap_or(NONE);
        let Some(ys) = head.get(&t) else { continue };
        if xs.len().saturating_mul(ys.len()) <= ALL_PAIRS {
            for &b in xs {
                for &h in ys {
                    consider(cx, work, lefts, (b, h), true, &mut cands)?;
                }
            }
        } else {
            let (m, n) = (xs.len(), ys.len());
            for (j, &h) in ys.iter().enumerate() {
                let centre = j * m / n;
                let (lo, hi) = (centre.saturating_sub(WINDOW), (centre + WINDOW + 1).min(m));
                for &b in xs.get(lo..hi).unwrap_or(&[]) {
                    consider(cx, work, lefts, (b, h), true, &mut cands)?;
                }
            }
        }
    }
    select(cx, st, work, cands)
}

/// Similar clauses anywhere: the head clauses are looked up in an index of the
/// words of the base clauses, and the nearest by rank are tried too.
fn similar_elsewhere(
    cx: &Cx<'_>,
    st: &mut State,
    work: &mut Work,
    lefts: (&Leftover, &Leftover),
) -> Result<(), MatchStop> {
    let (bl, hl) = lefts;
    let bfree: Vec<usize> = bl
        .clauses
        .iter()
        .copied()
        .filter(|&i| !st.bclaim[i])
        .collect();
    let hfree: Vec<usize> = hl
        .clauses
        .iter()
        .copied()
        .filter(|&i| !st.hclaim[i])
        .collect();
    if bfree.is_empty() || hfree.is_empty() {
        return Ok(());
    }
    // A word with more postings than the cap is not looked up: one more than the
    // cap is kept so that the list says it is over.
    let mut index: HashMap<u64, Vec<usize>> = HashMap::new();
    for &b in &bfree {
        let Some(Some(t)) = bl.tokens.get(b) else {
            continue;
        };
        work.tick(t.set.len() as u64 + 1)?;
        for &w in &t.set {
            let e = index.entry(w).or_default();
            if e.len() <= MAX_POSTINGS {
                e.push(b);
            }
        }
    }
    let mut cands = Vec::new();
    let (m, n) = (bfree.len(), hfree.len());
    let section_of = |side: &Side, i: usize| side.section_of.get(i).copied().unwrap_or(NONE);
    for (j, &h) in hfree.iter().enumerate() {
        let Some(Some(t)) = hl.tokens.get(h) else {
            continue;
        };
        let mut hits: Vec<usize> = Vec::new();
        work.tick(t.set.len() as u64 + 1)?;
        for w in &t.set {
            if let Some(e) = index.get(w).filter(|e| e.len() <= MAX_POSTINGS) {
                work.tick(e.len() as u64)?;
                hits.extend(e.iter().copied());
            }
        }
        work.tick(sort_cost(hits.len()))?;
        hits.sort_unstable();
        // The base clauses that share most words, then the lower index.
        let mut counted: Vec<(u32, usize)> = Vec::new();
        for &b in &hits {
            match counted.last_mut() {
                Some((c, last)) if *last == b => *c += 1,
                _ => counted.push((1, b)),
            }
        }
        work.tick(sort_cost(counted.len()))?;
        counted.sort_unstable_by_key(|&(c, b)| (Reverse(c), b));
        let mut chosen: Vec<usize> = counted
            .iter()
            .take(INDEX_CANDIDATES)
            .map(|&(_, b)| b)
            .collect();
        let centre = j * m / n;
        let (lo, hi) = (centre.saturating_sub(WINDOW), (centre + WINDOW + 1).min(m));
        for &b in bfree.get(lo..hi).unwrap_or(&[]) {
            if !chosen.contains(&b) {
                chosen.push(b);
            }
        }
        for b in chosen {
            let same = st.bsec.get(section_of(&cx.bs, b)).copied() == Some(section_of(&cx.hs, h))
                && section_of(&cx.hs, h) != NONE;
            consider(cx, work, lefts, (b, h), same, &mut cands)?;
        }
    }
    select(cx, st, work, cands)
}

// ---- M: where the pairs went -------------------------------------------------

/// Mark each pair `Moved` when its sections do not correspond, and `Reordered`
/// when it is off the longest run of its section pair.
fn relations(cx: &Cx<'_>, st: &mut State, work: &mut Work) -> Result<(), MatchStop> {
    let (bs, hs) = (&cx.bs, &cx.hs);
    work.tick(st.pairs.len() as u64 + 1)?;
    let State { bsec, pairs, .. } = st;
    for p in pairs.iter_mut() {
        let sb = bs.section_of.get(p.base).copied().unwrap_or(NONE);
        let sh = hs.section_of.get(p.head).copied().unwrap_or(NONE);
        let heading = hs.opens(p.head);
        // A heading is in the section it opens: it moved when its parent did.
        let (cb, ch) = if heading {
            (
                bs.sections.get(sb).map_or(NONE, |s| s.parent),
                hs.sections.get(sh).map_or(NONE, |s| s.parent),
            )
        } else {
            (sb, sh)
        };
        if bsec.get(cb).copied() != Some(ch) {
            p.relation = Relation::Moved;
        }
    }
    // The pairs that stayed in a pair of sections, by head section and position;
    // headings are grouped by the parent of their section, apart from clauses.
    let mut keyed: Vec<(usize, usize, usize, usize)> = Vec::new();
    for (k, p) in pairs.iter().enumerate() {
        if p.relation != Relation::InPlace {
            continue;
        }
        let sh = hs.section_of.get(p.head).copied().unwrap_or(NONE);
        let heading = hs.opens(p.head);
        let group = if heading {
            hs.sections.get(sh).map_or(NONE, |s| s.parent)
        } else {
            sh
        };
        keyed.push((usize::from(heading), group, p.head, k));
    }
    work.tick(sort_cost(keyed.len()))?;
    keyed.sort_unstable();
    let mut start = 0;
    while let Some(&(tag, group, _, _)) = keyed.get(start) {
        let len = keyed
            .iter()
            .skip(start)
            .take_while(|e| (e.0, e.1) == (tag, group))
            .count();
        let run = keyed.get(start..start + len).unwrap_or(&[]);
        let seq: Vec<usize> = run
            .iter()
            .map(|e| pairs.get(e.3).map_or(0, |p| p.base))
            .collect();
        work.tick(sort_cost(seq.len()) + 1)?;
        for (e, kept) in run.iter().zip(lis_keep(&seq)) {
            if let (false, Some(p)) = (kept, pairs.get_mut(e.3)) {
                p.relation = Relation::Reordered;
            }
        }
        start += len;
    }
    Ok(())
}

/// Pair the clauses of two sides of a file. `Err` when the work passes the limit
/// of `work`; `work.used` is then what was spent.
pub(crate) fn match_clauses(
    base: &SideInput<'_>,
    head: &SideInput<'_>,
    work: &mut Work,
) -> Result<Matching, MatchStop> {
    work.tick(1)?;
    if base.clauses.is_empty() || head.clauses.is_empty() {
        return Ok(Matching { pairs: Vec::new() });
    }
    let cx = Cx {
        bs: build(base, work)?,
        hs: build(head, work)?,
        b: base,
        h: head,
    };
    let mut st = State::new(&cx);
    section_exact(&cx, &mut st, work)?;
    let duplicates = exact_blocks(&cx, &mut st, work)?;
    sections_correspond(&cx, &mut st, work)?;
    exact_duplicates(&cx, &mut st, work, duplicates)?;
    let bl = leftover(base, &cx.bs, &st.bclaim, work)?;
    let hl = leftover(head, &cx.hs, &st.hclaim, work)?;
    labels(&cx, &mut st, work, (&bl, &hl))?;
    similar_in_sections(&cx, &mut st, work, (&bl, &hl))?;
    similar_elsewhere(&cx, &mut st, work, (&bl, &hl))?;
    relations(&cx, &mut st, work)?;
    work.tick(sort_cost(st.pairs.len()))?;
    st.pairs.sort_unstable_by_key(|p| (p.head, p.base));
    Ok(Matching { pairs: st.pairs })
}

#[cfg(test)]
mod tests {
    use super::super::clauses::{Clauses, clauses_of};
    use super::super::markdown::{MAX_MARKDOWN_SIDE_BYTES, heavy, parse_markdown};
    use super::*;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use Relation::*;
    use Via::*;

    // ---- fixtures ----------------------------------------------------------

    /// A side made from Markdown text: the text and its clauses.
    struct Parsed {
        text: String,
        clauses: Clauses,
    }

    impl Parsed {
        fn input(&self) -> SideInput<'_> {
            SideInput {
                clauses: &self.clauses.items,
                text: &self.text,
            }
        }

        /// The source text of clause `i`.
        fn source(&self, i: usize) -> String {
            let c = &self.clauses.items[i];
            self.text.get(c.range.clone()).expect("slices").to_string()
        }
    }

    fn parsed(text: &str) -> Parsed {
        let doc = parse_markdown(text).expect("parses");
        let clauses = clauses_of(text, &doc).expect("clauses");
        Parsed {
            text: text.to_string(),
            clauses,
        }
    }

    /// The matching of two texts under the cap of one file pair. The invariants
    /// of every matching are checked here, so that each test checks them.
    fn run(base: &str, head: &str) -> (Parsed, Parsed, Matching) {
        let (b, h) = (parsed(base), parsed(head));
        let mut work = Work::new(MAX_FILE_PAIR_WORK);
        let m = match_clauses(&b.input(), &h.input(), &mut work).expect("matches");
        invariants(&b, &h, &m);
        (b, h, m)
    }

    /// What holds of every matching: sorted by head then base, one-to-one, in
    /// range, `text_equal` is the digest, a score of 1000 is a text that is
    /// equal, a score is at most 1000, and the kind gate.
    fn invariants(b: &Parsed, h: &Parsed, m: &Matching) {
        let (bc, hc) = (&b.clauses.items, &h.clauses.items);
        let mut bases = BTreeSet::new();
        let mut heads = BTreeSet::new();
        for p in &m.pairs {
            let (x, y) = (&bc[p.base], &hc[p.head]);
            assert!(bases.insert(p.base), "base {} twice", p.base);
            assert!(heads.insert(p.head), "head {} twice", p.head);
            assert_eq!(p.text_equal, x.text_digest == y.text_digest, "{p:?}");
            assert_eq!(p.score_milli == 1000, p.text_equal, "{p:?}");
            assert!(p.score_milli <= 1000, "{p:?}");
            assert!(kinds_may_pair(b, h, p), "{p:?}");
        }
        let keys: Vec<(usize, usize)> = m.pairs.iter().map(|p| (p.head, p.base)).collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "not sorted: {keys:?}");
    }

    fn kinds_may_pair(b: &Parsed, h: &Parsed, p: &Pair) -> bool {
        use super::super::markdown::BlockKind::*;
        let (x, y) = (b.clauses.items[p.base].kind, h.clauses.items[p.head].kind);
        let text_like = |k| matches!(k, Paragraph | HtmlBlock | LinkDefinition | CodeBlock);
        x == y || (text_like(x) && text_like(y))
    }

    /// What a test reads of a pair: the source text of both ends and the rest.
    #[derive(Debug, PartialEq, Eq)]
    struct Got {
        base: String,
        head: String,
        via: Via,
        relation: Relation,
        score: u16,
        text_equal: bool,
        ambiguous: bool,
    }

    fn got(b: &Parsed, h: &Parsed, m: &Matching) -> Vec<Got> {
        m.pairs
            .iter()
            .map(|p| Got {
                base: b.source(p.base),
                head: h.source(p.head),
                via: p.via,
                relation: p.relation,
                score: p.score_milli,
                text_equal: p.text_equal,
                ambiguous: p.ambiguous,
            })
            .collect()
    }

    /// A pair of equal text.
    fn same(text: &str, via: Via, relation: Relation) -> Got {
        Got {
            base: text.to_string(),
            head: text.to_string(),
            via,
            relation,
            score: 1000,
            text_equal: true,
            ambiguous: false,
        }
    }

    /// A pair of different text.
    fn edit(base: &str, head: &str, via: Via, relation: Relation, score: u16) -> Got {
        Got {
            base: base.to_string(),
            head: head.to_string(),
            via,
            relation,
            score,
            text_equal: false,
            ambiguous: false,
        }
    }

    fn ambiguous(g: Got) -> Got {
        Got {
            ambiguous: true,
            ..g
        }
    }

    /// `(base, head)` of each pair, as indices.
    fn ix(m: &Matching) -> Vec<(usize, usize)> {
        m.pairs.iter().map(|p| (p.base, p.head)).collect()
    }

    fn no_pairs() -> Vec<Got> {
        Vec::new()
    }

    fn pairs_of(base: &str, head: &str) -> Vec<Got> {
        let (b, h, m) = run(base, head);
        got(&b, &h, &m)
    }

    /// `prefix1 prefix2 ... prefixN` for the numbers in `range`.
    fn words(prefix: &str, range: std::ops::RangeInclusive<usize>) -> String {
        range
            .map(|i| format!("{prefix}{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    // ---- P0: the section subtree hash --------------------------------------

    const DOC: &str = "# A\n\nOne.\n\n## B\n\nTwo.\n\nThree.\n\n# C\n\nFour.\n";

    #[test]
    fn p0_a_document_against_itself_is_paired_by_its_sections() {
        assert_eq!(
            pairs_of(DOC, DOC),
            [
                same("# A", SectionExact, InPlace),
                same("One.", SectionExact, InPlace),
                same("## B", SectionExact, InPlace),
                same("Two.", SectionExact, InPlace),
                same("Three.", SectionExact, InPlace),
                same("# C", SectionExact, InPlace),
                same("Four.", SectionExact, InPlace),
            ]
        );
    }

    #[test]
    fn p0_a_subtree_that_is_equal_and_moved_to_another_parent_is_moved() {
        let base = "# A\n\n## S\n\nAlpha body.\n\nBeta body.\n\n# B\n\nOther.\n";
        let head = "# A\n\n# B\n\nOther.\n\n## S\n\nAlpha body.\n\nBeta body.\n";
        assert_eq!(
            pairs_of(base, head),
            [
                same("# A", BlockExact, InPlace),
                same("# B", BlockExact, InPlace),
                same("Other.", BlockExact, InPlace),
                // The section moved, so its heading says so: what is in it
                // moved with it and stays in place in its section.
                same("## S", SectionExact, Moved),
                same("Alpha body.", SectionExact, InPlace),
                same("Beta body.", SectionExact, InPlace),
            ]
        );
    }

    #[test]
    fn p0_two_equal_sections_pair_each_with_the_one_on_its_own_path() {
        // The two `## S` are equal, so no hash is unique: only the path tells
        // them apart. The paragraphs of A and B differ, so nothing above them
        // is equal.
        let base =
            "# A\n\nZebra yoga.\n\n## S\n\nShared.\n\n# B\n\nMango kiwi.\n\n## S\n\nShared.\n";
        let head =
            "# A\n\nQuartz xenon.\n\n## S\n\nShared.\n\n# B\n\nPlum lime.\n\n## S\n\nShared.\n";
        let (b, h, m) = run(base, head);
        assert_eq!(ix(&m), [(0, 0), (2, 2), (3, 3), (4, 4), (6, 6), (7, 7)]);
        assert_eq!(
            got(&b, &h, &m),
            [
                same("# A", BlockExact, InPlace),
                same("## S", SectionExact, InPlace),
                same("Shared.", SectionExact, InPlace),
                same("# B", BlockExact, InPlace),
                same("## S", SectionExact, InPlace),
                same("Shared.", SectionExact, InPlace),
            ]
        );
    }

    /// The ambiguous flags of the pairs of one pass.
    fn flags_via(base: &str, head: &str, via: Via) -> Vec<bool> {
        let (b, h, m) = run(base, head);
        got(&b, &h, &m)
            .into_iter()
            .filter(|g| g.via == via)
            .map(|g| g.ambiguous)
            .collect()
    }

    #[test]
    fn p0_two_equal_sections_on_the_head_side_make_every_pair_of_the_subtree_ambiguous() {
        // The base has one `## S` with a child; the head has two. The two head
        // sections have one hash and one path, so the pair of the first one is
        // by order: its heading, its clause, its child heading and its clause.
        let base = "# A\n\nZebra yoga.\n\n## S\n\nShared.\n\n### T\n\nInner.\n";
        let head = "# A\n\nQuartz xenon.\n\n## S\n\nShared.\n\n### T\n\nInner.\n\n## S\n\nShared.\n\n### T\n\nInner.\n";
        assert_eq!(flags_via(base, head, SectionExact), [true; 4]);
    }

    #[test]
    fn p0_two_equal_sections_on_the_base_side_make_every_pair_of_the_subtree_ambiguous() {
        let base = "# A\n\nZebra yoga.\n\n## S\n\nShared.\n\n### T\n\nInner.\n\n## S\n\nShared.\n\n### T\n\nInner.\n";
        let head = "# A\n\nQuartz xenon.\n\n## S\n\nShared.\n\n### T\n\nInner.\n";
        assert_eq!(flags_via(base, head, SectionExact), [true; 4]);
    }

    #[test]
    fn p0_counts_the_sections_of_a_hash_and_path_over_the_whole_file_not_the_free_ones() {
        // Pins the behaviour that review round 2 (G1) found. Two `### S` of one
        // hash and one path stand on each side, one under each `## A`. The
        // subtree of the first `## A` (body `foo`) is claimed first and carries
        // its own `### S`, unflagged. The `### S` under the second `## A` (body
        // `bar` and `baz`, which differ) is then the only one still free on each
        // side, and it says `ambiguous`, because two stood on a side when the
        // pass began. The flag only adds attention (P4), and the ADR says so.
        let base = "# T\n\n## A\n\nfoo.\n\n### S\n\nX.\n\n## A\n\nbar.\n\n### S\n\nX.\n";
        let head = "# T\n\n## A\n\nfoo.\n\n### S\n\nX.\n\n## A\n\nbaz.\n\n### S\n\nX.\n";
        let flags = flags_via(base, head, SectionExact);
        assert_eq!(flags.iter().filter(|&&f| f).count(), 2, "{flags:?}");
        assert_eq!(flags.iter().filter(|&&f| !f).count(), 4, "{flags:?}");
    }

    #[test]
    fn p0_one_section_on_each_side_is_not_ambiguous() {
        let base = "# A\n\nZebra yoga.\n\n## S\n\nShared.\n\n### T\n\nInner.\n";
        let head = "# A\n\nQuartz xenon.\n\n## S\n\nShared.\n\n### T\n\nInner.\n";
        assert_eq!(flags_via(base, head, SectionExact), [false; 4]);
    }

    #[test]
    fn p0_a_level_change_keeps_the_pair_and_the_text_differs() {
        // The key of a heading has no level, so the subtree hash is equal. The
        // heading text of the clause has the marks, so the text is not equal and
        // the score stays under 1000 (a score of 1000 is a text that is equal).
        assert_eq!(
            pairs_of("# A\n\n## S\n\nBody.\n", "# A\n\n### S\n\nBody.\n"),
            [
                same("# A", SectionExact, InPlace),
                edit("## S", "### S", SectionExact, InPlace, 999),
                same("Body.", SectionExact, InPlace),
            ]
        );
    }

    #[test]
    fn p0_a_heading_promoted_to_another_parent_is_moved() {
        assert_eq!(
            pairs_of("# A\n\n## S\n\nBody.\n", "# A\n\n# S\n\nBody.\n"),
            [
                same("# A", BlockExact, InPlace),
                edit("## S", "# S", SectionExact, Moved, 999),
                same("Body.", SectionExact, InPlace),
            ]
        );
    }

    // ---- P1: exact text ----------------------------------------------------

    #[test]
    fn p1a_equal_text_on_the_same_path_pairs_in_document_order() {
        let base = "# T\n\nSame.\n\nSame.\n\nZebra yoga.\n";
        let head = "# T\n\nSame.\n\nSame.\n\nQuartz xenon.\n";
        let (b, h, m) = run(base, head);
        assert_eq!(ix(&m), [(0, 0), (1, 1), (2, 2)]);
        // Two equal clauses on each side: nothing tells the pairs apart.
        assert_eq!(
            got(&b, &h, &m),
            [
                same("# T", BlockExact, InPlace),
                ambiguous(same("Same.", BlockExact, InPlace)),
                ambiguous(same("Same.", BlockExact, InPlace)),
            ]
        );
    }

    /// The pairs of a text, as `(ambiguous, relation)` for each, in order.
    fn flags_of(base: &str, head: &str, text: &str) -> Vec<(bool, Relation)> {
        let (b, h, m) = run(base, head);
        got(&b, &h, &m)
            .into_iter()
            .filter(|g| g.base == text)
            .map(|g| (g.ambiguous, g.relation))
            .collect()
    }

    #[test]
    fn p1a_one_equal_clause_on_each_side_is_not_ambiguous() {
        assert_eq!(
            flags_of(
                "# T\n\nSame.\n\nZebra yoga.\n",
                "# T\n\nSame.\n\nQuartz xenon.\n",
                "Same."
            ),
            [(false, InPlace)]
        );
    }

    #[test]
    fn p1a_one_equal_clause_against_two_is_ambiguous() {
        assert_eq!(
            flags_of("# T\n\nSame.\n", "# T\n\nSame.\n\nSame.\n", "Same."),
            [(true, InPlace)]
        );
    }

    #[test]
    fn p1a_two_equal_clauses_against_one_are_ambiguous() {
        assert_eq!(
            flags_of("# T\n\nSame.\n\nSame.\n", "# T\n\nSame.\n", "Same."),
            [(true, InPlace)]
        );
    }

    #[test]
    fn p1a_two_equal_clauses_against_two_are_ambiguous() {
        assert_eq!(
            flags_of(
                "# T\n\nSame.\n\nSame.\n\nZebra yoga.\n",
                "# T\n\nSame.\n\nSame.\n\nQuartz xenon.\n",
                "Same."
            ),
            [(true, InPlace), (true, InPlace)]
        );
    }

    #[test]
    fn p1a_an_equal_clause_on_another_path_does_not_make_a_pair_ambiguous() {
        // `Same.` is once in each `## S`: the groups of the same path have one
        // clause each, though the text is twice in the file. The sections are
        // different, so P0 does not pair them.
        let base = "# T\n\n## S\n\nSame.\n\nZebra yoga.\n\n## U\n\nSame.\n\nMango kiwi.\n";
        let head = "# T\n\n## S\n\nSame.\n\nQuartz xenon.\n\n## U\n\nSame.\n\nPlum lime.\n";
        assert_eq!(
            flags_of(base, head, "Same."),
            [(false, InPlace), (false, InPlace)]
        );
    }

    #[test]
    fn an_inserted_copy_at_the_top_pairs_the_first_copy_and_says_ambiguous() {
        // The head has `A` at the top and again after `X`. Nothing says which
        // copy is the old one, so the pair says so.
        let (b, h, m) = run("X\n\nA\n", "A\n\nX\n\nA\n");
        let pairs = got(&b, &h, &m);
        let a: Vec<_> = pairs.iter().filter(|g| g.base == "A").collect();
        assert_eq!(a.len(), 1, "{pairs:?}");
        assert!(a[0].ambiguous, "{pairs:?}");
        assert_eq!(a[0].via, BlockExact);
    }

    #[test]
    fn p1b_equal_text_unique_on_both_sides_pairs_elsewhere_and_is_moved() {
        let base = "# A\n\nPara one.\n\n# B\n\nPara two.\n";
        let head = "# A\n\n# B\n\nPara two.\n\nPara one.\n";
        assert_eq!(
            pairs_of(base, head),
            [
                same("# A", BlockExact, InPlace),
                same("# B", BlockExact, InPlace),
                same("Para two.", BlockExact, InPlace),
                same("Para one.", BlockExact, Moved),
            ]
        );
    }

    #[test]
    fn p1_equal_text_of_two_kinds_does_not_pair_exactly() {
        // A paragraph and a table row with the same text are not equal clauses.
        let got = pairs_of("| x |\n|---|\n", "| x |\n");
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn p1c_duplicates_pair_inside_corresponding_sections() {
        // The sections have different headings, so the duplicates are not on one
        // path. The two unique paragraphs make the sections correspond (votes),
        // and the duplicates then pair in order inside them: not ambiguous.
        let base = "# A\n\nDup text.\n\nDup text.\n\nAnchor one.\n\nAnchor two.\n";
        let head = "# B\n\nDup text.\n\nDup text.\n\nAnchor one.\n\nAnchor two.\n";
        let (b, h, m) = run(base, head);
        assert_eq!(ix(&m), [(0, 0), (1, 1), (2, 2), (3, 3), (4, 4)]);
        assert_eq!(
            got(&b, &h, &m),
            [
                edit("# A", "# B", BlockSimilar, InPlace, 0),
                same("Dup text.", BlockExact, InPlace),
                same("Dup text.", BlockExact, InPlace),
                same("Anchor one.", BlockExact, InPlace),
                same("Anchor two.", BlockExact, InPlace),
            ]
        );
    }

    #[test]
    fn p1c_duplicates_in_sections_that_do_not_correspond_pair_by_order_and_are_ambiguous() {
        let got = pairs_of("# A\n\nDup.\n\nDup.\n", "# C\n\nDup.\n\nDup.\n");
        assert_eq!(
            got,
            [
                ambiguous(same("Dup.", BlockExact, Moved)),
                ambiguous(same("Dup.", BlockExact, Moved)),
            ]
        );
    }

    #[test]
    fn p1c_a_clause_with_more_copies_on_one_side_leaves_the_rest_unpaired() {
        // Three copies against two: two pairs, in order, and one clause left.
        let (b, h, m) = run("Dup.\n\nDup.\n\nDup.\n", "Dup.\n\nDup.\n");
        assert_eq!(ix(&m), [(0, 0), (1, 1)]);
        assert_eq!(b.clauses.items.len(), 3);
        assert_eq!(h.clauses.items.len(), 2);
    }

    // ---- S: section correspondence -----------------------------------------

    #[test]
    fn s_a_renamed_heading_corresponds_by_the_votes_of_its_exact_clauses() {
        let base = "# A\n\n## Old name\n\nBody x.\n\nBody y.\n";
        let head = "# A\n\n## New name\n\nBody x.\n\nBody y.\n";
        assert_eq!(
            pairs_of(base, head),
            [
                same("# A", BlockExact, InPlace),
                // Paired by the section, scored by the words of the headings:
                // `old name` against `new name` shares one of two words.
                edit("## Old name", "## New name", BlockSimilar, InPlace, 500),
                same("Body x.", BlockExact, InPlace),
                same("Body y.", BlockExact, InPlace),
            ]
        );
    }

    #[test]
    fn s_a_renamed_heading_pairs_through_its_section_even_when_no_word_is_shared() {
        // Not by the score: the score is 0 and the headings are still a pair.
        let base = "# A\n\n## Old name\n\nBody x.\n\nBody y.\n";
        let head = "# A\n\n## Zzz\n\nBody x.\n\nBody y.\n";
        assert_eq!(
            pairs_of(base, head),
            [
                same("# A", BlockExact, InPlace),
                edit("## Old name", "## Zzz", BlockSimilar, InPlace, 0),
                same("Body x.", BlockExact, InPlace),
                same("Body y.", BlockExact, InPlace),
            ]
        );
    }

    #[test]
    fn s_a_section_with_no_body_pairs_through_its_paired_children() {
        let base = "# Parent\n\n## One\n\nBody one.\n\n## Two\n\nBody two.\n";
        let head = "# Renamed parent\n\n## One\n\nBody one.\n\n## Two\n\nBody two.\n";
        assert_eq!(
            pairs_of(base, head),
            [
                edit("# Parent", "# Renamed parent", BlockSimilar, InPlace, 667),
                same("## One", SectionExact, InPlace),
                same("Body one.", SectionExact, InPlace),
                same("## Two", SectionExact, InPlace),
                same("Body two.", SectionExact, InPlace),
            ]
        );
    }

    #[test]
    fn s_six_levels_renamed_pair_one_level_each_round() {
        let level = |marks: &str, name: &str| format!("{marks} {name}\n\n");
        let build = |p: &str| {
            let mut s = String::new();
            for n in 1..=6 {
                s += &level(&"#".repeat(n), &format!("{p}{n}"));
            }
            s + "Deep body.\n"
        };
        let (b, h, m) = run(&build("L"), &build("N"));
        let got = got(&b, &h, &m);
        assert_eq!(got.len(), 7);
        for (n, g) in got.iter().take(6).enumerate() {
            let marks = "#".repeat(n + 1);
            assert_eq!(
                *g,
                edit(
                    &format!("{marks} L{}", n + 1),
                    &format!("{marks} N{}", n + 1),
                    BlockSimilar,
                    InPlace,
                    0
                )
            );
        }
        assert_eq!(got[6], same("Deep body.", BlockExact, InPlace));
    }

    #[test]
    fn s_two_sections_with_one_vote_each_pair_on_the_same_path_first() {
        // The paragraph of A moved to B, and B kept its own. Both votes count
        // one: A with B must not win over B with B.
        let base = "# A\n\nMoves.\n\n# B\n\nStays.\n";
        let head = "# A\n\n# B\n\nStays.\n\nMoves.\n";
        let got = pairs_of(base, head);
        assert!(
            got.contains(&same("Stays.", BlockExact, InPlace)),
            "{got:?}"
        );
        assert!(got.contains(&same("Moves.", BlockExact, Moved)), "{got:?}");
    }

    // ---- heading mutations -------------------------------------------------

    #[test]
    fn a_moved_section_is_reordered_among_its_siblings() {
        let base = "# A\n\n## S1\n\ns1 text.\n\n## S2\n\ns2 text.\n\n## S3\n\ns3 text.\n";
        let head = "# A\n\n## S1\n\ns1 text.\n\n## S3\n\ns3 text.\n\n## S2\n\ns2 text.\n";
        assert_eq!(
            pairs_of(base, head),
            [
                same("# A", BlockExact, InPlace),
                same("## S1", SectionExact, InPlace),
                same("s1 text.", SectionExact, InPlace),
                // The longest run among the headings is S1, S2.
                same("## S3", SectionExact, Reordered),
                same("s3 text.", SectionExact, InPlace),
                same("## S2", SectionExact, InPlace),
                same("s2 text.", SectionExact, InPlace),
            ]
        );
    }

    // ---- L: labels ---------------------------------------------------------

    #[test]
    fn l_a_lead_in_pairs_two_paragraphs_whose_words_differ_a_lot() {
        let base = "Anchor text.\n\n**Lead.** apple banana cherry date elder fig grape\n";
        let head = "Anchor text.\n\n**Lead.** one two three apple\n";
        // Dice: 2 shared words (lead, apple) of 8 and 5: 4/13.
        assert_eq!(
            pairs_of(base, head),
            [
                same("Anchor text.", BlockExact, InPlace),
                edit(
                    "**Lead.** apple banana cherry date elder fig grape",
                    "**Lead.** one two three apple",
                    Label,
                    InPlace,
                    308
                ),
            ]
        );
    }

    #[test]
    fn l_the_first_cell_of_a_table_row_is_a_label_at_dice_0_15() {
        let table = |detail: &str, phase: &str| {
            format!("| Key | Detail | Phase |\n|---|---|---|\n| Gate | {detail} | {phase} |\n")
        };
        // 6 and 7 words with one shared: 2/13 = 0.1538.
        let (b, h) = (
            table("one two three four", "m1"),
            table("five six seven eight nine", "m2"),
        );
        assert_eq!(
            pairs_of(&b, &h),
            [
                same("| Key | Detail | Phase |", BlockExact, InPlace),
                edit(
                    "| Gate | one two three four | m1 |",
                    "| Gate | five six seven eight nine | m2 |",
                    Label,
                    InPlace,
                    154
                ),
            ]
        );
        // 6 and 8 words with one shared: 2/14 = 0.1429, under the 0.15.
        let h = table("five six seven eight nine ten", "m2");
        assert_eq!(
            pairs_of(&b, &h),
            [same("| Key | Detail | Phase |", BlockExact, InPlace)]
        );
    }

    #[test]
    fn l_a_label_that_is_twice_on_one_side_pairs_nothing() {
        let base = "Anchor text.\n\n**Lead.** apple banana cherry date elder fig grape\n";
        let head = "Anchor text.\n\n**Lead.** one two three apple\n\n**Lead.** four five six\n";
        let got = pairs_of(base, head);
        assert_eq!(got, [same("Anchor text.", BlockExact, InPlace)]);
    }

    // ---- P2: similar clauses -----------------------------------------------

    #[test]
    fn p2_dice_at_one_half_is_accepted_and_just_under_it_is_not() {
        // 120 words each, 60 of them shared: 120/240 = 0.5.
        let base = words("w", 1..=120);
        let at_half = format!("{} {}", words("w", 1..=60), words("x", 1..=60));
        assert_eq!(
            pairs_of(&base, &at_half),
            [edit(&base, &at_half, BlockSimilar, InPlace, 500)]
        );
        // 120 and 121 words, 60 shared: 120/241 = 0.4979, which is 498.
        let under = format!("{} {}", words("w", 1..=60), words("x", 1..=61));
        assert_eq!(pairs_of(&base, &under), no_pairs());
        // And the same two small: 4 and 4 words with 2 shared is 0.5.
        assert_eq!(
            pairs_of("a b c d\n", "a b e f\n"),
            [edit("a b c d", "a b e f", BlockSimilar, InPlace, 500)]
        );
        assert_eq!(pairs_of("a b c d\n", "a e f g\n"), no_pairs());
    }

    #[test]
    fn p2_words_are_lower_cased_unicode_words_and_a_set() {
        // Case and repeats do not change the set: the clauses are the same set.
        let got = pairs_of("Alpha beta, ALPHA gamma.\n", "alpha gamma beta\n");
        assert_eq!(
            got,
            [edit(
                "Alpha beta, ALPHA gamma.",
                "alpha gamma beta",
                BlockSimilar,
                InPlace,
                999
            )]
        );
    }

    #[test]
    fn p2_two_clauses_with_no_words_do_not_pair_unless_their_text_is_equal() {
        assert_eq!(
            pairs_of("```\n???\n```\n", "```\n!!!\n```\n"),
            no_pairs(),
            "no words is no evidence"
        );
        assert_eq!(
            pairs_of("```\n???\n```\n", "```\n???\n```\n"),
            [same("```\n???\n```", SectionExact, InPlace)]
        );
    }

    #[test]
    fn p2a_a_similar_clause_inside_a_corresponding_section() {
        let base = "# S\n\nKeep.\n\nThe quick brown fox jumps over the lazy dog.\n";
        let head = "# S\n\nKeep.\n\nThe quick brown fox jumps over the lazy cat.\n";
        // 8 distinct words each (the, quick, brown, fox, jumps, over, lazy, dog
        // and cat), 7 shared: 14/16.
        assert_eq!(
            pairs_of(base, head),
            [
                same("# S", BlockExact, InPlace),
                same("Keep.", BlockExact, InPlace),
                edit(
                    "The quick brown fox jumps over the lazy dog.",
                    "The quick brown fox jumps over the lazy cat.",
                    BlockSimilar,
                    InPlace,
                    875
                ),
            ]
        );
    }

    #[test]
    fn p2a_a_section_with_many_clauses_scores_a_window_and_still_pairs_each() {
        // 40 by 40 is 1,600 pairs, over the 1,024 of the all-pairs rule, so each
        // head clause is scored against 9 base clauses by relative rank.
        let make = |tail: &str| {
            let mut s = String::from("# S\n\n");
            for i in 0..40 {
                s += &format!("red green blue yellow q{i}{tail}\n\n");
            }
            s
        };
        let (b, h, m) = run(&make(""), &make(" extra"));
        assert_eq!(m.pairs.len(), 41);
        let items: Vec<(usize, usize)> = ix(&m);
        assert_eq!(items, (0..41).map(|i| (i, i)).collect::<Vec<_>>());
        // Dice of `red green blue yellow qN` and the same with `extra`: 10/11.
        for p in m.pairs.iter().skip(1) {
            assert_eq!(
                (p.via, p.score_milli, p.relation),
                (BlockSimilar, 909, InPlace)
            );
        }
        let _ = (b, h);
    }

    #[test]
    fn p2b_a_similar_clause_in_another_section_pairs_through_the_index_and_is_moved() {
        let base = "# A\n\nRare token zxqv appears in this particular clause.\n\n# B\n\nOther content stays.\n";
        let head = "# A\n\n# B\n\nOther content stays.\n\nRare token zxqv appears in this particular clause now.\n";
        // 8 and 9 words, 8 shared: 16/17.
        assert_eq!(
            pairs_of(base, head),
            [
                same("# A", BlockExact, InPlace),
                same("# B", BlockExact, InPlace),
                same("Other content stays.", BlockExact, InPlace),
                edit(
                    "Rare token zxqv appears in this particular clause.",
                    "Rare token zxqv appears in this particular clause now.",
                    BlockSimilar,
                    Moved,
                    941
                ),
            ]
        );
    }

    // ---- the kind gate -----------------------------------------------------

    #[test]
    fn the_text_like_kinds_pair_across_kinds() {
        // A comment that was uncommented, and a fence that was removed.
        assert_eq!(
            pairs_of(
                "<!-- Tell us what happens instead. -->\n",
                "Tell us what happens instead.\n"
            ),
            [edit(
                "<!-- Tell us what happens instead. -->",
                "Tell us what happens instead.",
                BlockSimilar,
                InPlace,
                999
            )]
        );
        assert_eq!(
            pairs_of(
                "```\nalpha beta gamma delta\n```\n",
                "alpha beta gamma delta\n"
            ),
            [edit(
                "```\nalpha beta gamma delta\n```",
                "alpha beta gamma delta",
                BlockSimilar,
                InPlace,
                999
            )]
        );
        assert_eq!(
            pairs_of(
                "[a]: http://example.com/x \"one two\"\n",
                "a http example.com x one two\n"
            )
            .len(),
            1
        );
    }

    #[test]
    fn a_table_row_never_pairs_with_a_paragraph() {
        assert_eq!(
            pairs_of("| alpha beta gamma |\n|---|\n", "alpha beta gamma\n"),
            no_pairs()
        );
        assert_eq!(
            pairs_of("alpha beta gamma\n", "| alpha beta gamma |\n|---|\n"),
            no_pairs()
        );
        // Two rows pair.
        assert_eq!(
            pairs_of(
                "| alpha beta gamma |\n|---|\n",
                "| alpha beta gamma delta |\n|---|\n"
            ),
            [edit(
                "| alpha beta gamma |",
                "| alpha beta gamma delta |",
                BlockSimilar,
                InPlace,
                857
            )]
        );
    }

    #[test]
    fn front_matter_pairs_with_front_matter_only() {
        let base = "---\ntitle: alpha beta gamma\n---\n\nbody text\n";
        let head = "---\ntitle: alpha beta gamma delta\n---\n\nbody text\n";
        assert_eq!(
            pairs_of(base, head),
            [
                edit(
                    "---\ntitle: alpha beta gamma\n---",
                    "---\ntitle: alpha beta gamma delta\n---",
                    BlockSimilar,
                    InPlace,
                    889
                ),
                same("body text", BlockExact, InPlace),
            ]
        );
        assert_eq!(
            pairs_of(
                "---\ntitle: alpha beta gamma\n---\n",
                "title alpha beta gamma\n"
            ),
            no_pairs()
        );
    }

    #[test]
    fn a_heading_pairs_with_a_heading_only() {
        // A heading that opens a section and a paragraph: no pair.
        assert_eq!(
            pairs_of("# Alpha beta gamma\n", "Alpha beta gamma\n"),
            no_pairs()
        );
        // The same inside a quote, where a heading opens no section.
        assert_eq!(
            pairs_of("> # Alpha beta gamma\n", "> Alpha beta gamma\n"),
            no_pairs()
        );
        assert_eq!(
            pairs_of("> # Alpha beta gamma\n", "> # Alpha beta gamma delta\n"),
            [edit(
                "# Alpha beta gamma",
                "# Alpha beta gamma delta",
                BlockSimilar,
                InPlace,
                857
            )]
        );
    }

    #[test]
    fn a_heading_that_opens_a_section_pairs_only_through_its_section() {
        // Two headings with most words shared, but no body, no path and no child
        // in common: the sections do not correspond, so the headings do not.
        let got = pairs_of("# Alpha beta gamma delta\n", "# Alpha beta gamma epsilon\n");
        assert_eq!(got, no_pairs());
    }

    // ---- M: moves and reorders ---------------------------------------------

    #[test]
    fn m_a_clause_off_the_longest_increasing_run_is_reordered() {
        let base = "# S\n\nA para.\n\nB para.\n\nC para.\n\nD para.\n";
        let head = "# S\n\nB para.\n\nC para.\n\nD para.\n\nA para.\n";
        assert_eq!(
            pairs_of(base, head),
            [
                same("# S", BlockExact, InPlace),
                same("B para.", BlockExact, InPlace),
                same("C para.", BlockExact, InPlace),
                same("D para.", BlockExact, InPlace),
                same("A para.", BlockExact, Reordered),
            ]
        );
    }

    #[test]
    fn m_the_longest_run_is_found_by_patience() {
        assert_eq!(lis_keep(&[]), Vec::<bool>::new());
        assert_eq!(lis_keep(&[7]), [true]);
        assert_eq!(lis_keep(&[1, 2, 3]), [true, true, true]);
        assert_eq!(lis_keep(&[1, 5, 3]), [true, false, true]);
        assert_eq!(lis_keep(&[3, 2, 1]), [false, false, true]);
        assert_eq!(lis_keep(&[2, 3, 4, 1]), [true, true, true, false]);
    }

    #[test]
    fn m_the_longest_run_has_the_length_of_a_brute_force_search() {
        // A fixed generator: 300 sequences of distinct numbers of length 0 to 9.
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..300 {
            let n = (next() % 10) as usize;
            let mut seq: Vec<usize> = (0..n).collect();
            for i in (1..n).rev() {
                seq.swap(i, (next() % (i as u64 + 1)) as usize);
            }
            let keep = lis_keep(&seq);
            let kept: Vec<usize> = (0..n).filter(|&i| keep[i]).map(|i| seq[i]).collect();
            assert!(kept.windows(2).all(|w| w[0] < w[1]), "{seq:?} {kept:?}");
            let mut best = 0;
            for mask in 0u32..1 << n {
                let run: Vec<usize> = (0..n)
                    .filter(|i| mask >> i & 1 == 1)
                    .map(|i| seq[i])
                    .collect();
                if run.windows(2).all(|w| w[0] < w[1]) {
                    best = best.max(run.len());
                }
            }
            assert_eq!(kept.len(), best, "{seq:?}");
        }
    }

    // ---- ties, one-to-one, determinism -------------------------------------

    #[test]
    fn the_tie_order_is_score_then_distance_then_the_lower_base() {
        // Equal scores and equal distances: the lower base clause wins.
        let base = "red green blue yellow orange\n\nM.\n\nred green blue yellow purple\n";
        let head = "Qqqq www.\n\nred green blue yellow pink\n\nM.\n";
        assert_eq!(
            pairs_of(base, head),
            [
                edit(
                    "red green blue yellow orange",
                    "red green blue yellow pink",
                    BlockSimilar,
                    InPlace,
                    800
                ),
                same("M.", BlockExact, InPlace),
            ]
        );
        // The nearer one wins over the lower one.
        let base = "red green blue yellow orange\n\nred green blue yellow purple\n";
        let head = "Qqqq www.\n\nred green blue yellow pink\n";
        assert_eq!(
            pairs_of(base, head),
            [edit(
                "red green blue yellow purple",
                "red green blue yellow pink",
                BlockSimilar,
                InPlace,
                800
            )]
        );
    }

    #[test]
    fn the_better_score_wins_over_the_nearer_clause() {
        let base = "alpha beta gamma delta epsilon\n\nalpha beta gamma delta\n";
        let head = "alpha beta gamma delta zeta\n";
        // Clause 0 is the nearer one: 4 shared words of 5 and 5 give 0.8. Clause 1
        // is one place away: 4 shared of 4 and 5 give 0.889, and it wins.
        assert_eq!(
            pairs_of(base, head),
            [edit(
                "alpha beta gamma delta",
                "alpha beta gamma delta zeta",
                BlockSimilar,
                InPlace,
                889
            )]
        );
    }

    #[test]
    fn a_base_clause_pairs_with_at_most_one_head_clause() {
        let base = "red green blue yellow orange\n";
        let head = "red green blue yellow pink\n\nred green blue yellow plum\n";
        let (b, h, m) = run(base, head);
        assert_eq!(
            got(&b, &h, &m),
            [edit(
                "red green blue yellow orange",
                "red green blue yellow pink",
                BlockSimilar,
                InPlace,
                800
            )]
        );
        // And a head clause with at most one base clause.
        let (b, h, m) = run(head, base);
        assert_eq!(got(&b, &h, &m).len(), 1);
    }

    #[test]
    fn two_runs_give_equal_output_and_the_same_work() {
        let text = std::fs::read_to_string(repo_root().join(SPEC)).expect("reads the spec");
        let edited = text.replacen("the", "THE", 3);
        let (b, h) = (parsed(&text), parsed(&edited));
        let go = || {
            let mut w = Work::new(MAX_FILE_PAIR_WORK);
            let m = match_clauses(&b.input(), &h.input(), &mut w).expect("matches");
            (m, w.used)
        };
        let (a, x) = go();
        let (c, y) = go();
        assert_eq!(a, c);
        assert_eq!(x, y);
        assert!(x > 0);
        invariants(&b, &h, &a);
    }

    // ---- empty sides, and the edges of the input ---------------------------

    #[test]
    fn empty_sides_have_no_pairs() {
        assert_eq!(pairs_of("", ""), no_pairs());
        assert_eq!(pairs_of("\n\n  \n", "\n"), no_pairs());
        assert_eq!(pairs_of("", "# A\n\nText.\n"), no_pairs());
        assert_eq!(pairs_of("# A\n\nText.\n", ""), no_pairs());
    }

    #[test]
    fn a_side_with_only_front_matter() {
        let fm = "---\na: 1\n---\n";
        assert_eq!(
            pairs_of(fm, fm),
            [same("---\na: 1\n---", SectionExact, InPlace)]
        );
        assert_eq!(
            pairs_of(fm, "---\na: 2\n---\n"),
            [edit(
                "---\na: 1\n---",
                "---\na: 2\n---",
                BlockSimilar,
                InPlace,
                500
            )]
        );
        assert_eq!(pairs_of(fm, "# A\n\nText.\n"), no_pairs());
        // With a body on one side only, the front matter still pairs.
        assert_eq!(
            pairs_of(fm, "---\na: 1\n---\n\nBody text.\n"),
            [same("---\na: 1\n---", BlockExact, InPlace)]
        );
    }

    #[test]
    fn a_clause_whose_range_is_not_in_the_text_does_not_stop_the_matching() {
        let b = parsed("# A\n\nText one.\n\nText two.\n");
        let mut forged = b.clauses.items.clone();
        for c in &mut forged {
            c.range = 1_000..2_000;
        }
        let side = SideInput {
            clauses: &forged,
            text: &b.text,
        };
        let mut w = Work::new(MAX_FILE_PAIR_WORK);
        let m = match_clauses(&side, &b.input(), &mut w).expect("no panic");
        let m2 = match_clauses(&b.input(), &side, &mut w).expect("no panic");
        let m3 = match_clauses(&side, &side, &mut w).expect("no panic");
        // Whatever they are, the pairs are in range and one to one.
        for m in [m, m2, m3] {
            let heads: BTreeSet<usize> = m.pairs.iter().map(|p| p.head).collect();
            assert_eq!(heads.len(), m.pairs.len());
            assert!(m.pairs.iter().all(|p| p.base < 3 && p.head < 3));
        }
    }

    // ---- the work counter --------------------------------------------------

    #[test]
    fn a_pair_of_sides_that_needs_more_than_the_limit_stops_with_budget_and_nothing_else() {
        let base = (0..300)
            .map(|i| format!("red green blue q{i}\n\n"))
            .collect::<String>();
        let head = (0..300)
            .map(|i| format!("red green blue q{i} z\n\n"))
            .collect::<String>();
        let (b, h) = (parsed(&base), parsed(&head));
        let mut free = Work::new(MAX_FILE_PAIR_WORK);
        let ok = match_clauses(&b.input(), &h.input(), &mut free).expect("matches");
        assert_eq!(ok.pairs.len(), 300);
        let used = free.used;
        assert!(used > 1000, "{used}");
        // The limit is exact: the work of a run fits it, one unit less does not.
        let mut at = Work::new(used);
        assert_eq!(match_clauses(&b.input(), &h.input(), &mut at), Ok(ok));
        assert_eq!(at.used, used);
        let mut under = Work::new(used - 1);
        assert_eq!(
            match_clauses(&b.input(), &h.input(), &mut under),
            Err(MatchStop::Budget)
        );
        assert!(under.used > under.limit);
        let mut none = Work::new(0);
        assert_eq!(
            match_clauses(&b.input(), &h.input(), &mut none),
            Err(MatchStop::Budget)
        );
    }

    #[test]
    fn work_ticks_trip_past_the_limit_and_stay_tripped() {
        let mut w = Work::new(10);
        assert_eq!(w.tick(10), Ok(()));
        assert_eq!(w.tick(1), Err(MatchStop::Budget));
        assert_eq!(w.tick(0), Err(MatchStop::Budget));
        assert_eq!(w.used, 11);
        let mut big = Work::new(u64::MAX - 1);
        assert_eq!(big.tick(u64::MAX - 1), Ok(()));
        assert_eq!(big.tick(u64::MAX), Err(MatchStop::Budget));
        assert_eq!(big.used, u64::MAX, "saturates");
    }

    #[test]
    fn the_work_of_a_pair_is_charged_to_the_model() {
        let mut model = Work::new(MAX_MODEL_WORK);
        let p = model.pair();
        assert_eq!(p.limit, MAX_FILE_PAIR_WORK);
        assert_eq!(p.used, 0);
        // What is left of the model is the limit of a pair when it is lower.
        model.used = MAX_MODEL_WORK - 100;
        assert_eq!(model.pair().limit, 100);
        model.used = MAX_MODEL_WORK + 5;
        assert_eq!(model.pair().limit, 0);
        // Charging adds what the pair spent and trips past the limit.
        let mut model = Work::new(1_000);
        let mut p = model.pair();
        p.tick(600).expect("fits");
        assert_eq!(model.charge(&p), Ok(()));
        assert_eq!(model.used, 600);
        assert_eq!(model.charge(&p), Err(MatchStop::Budget));
        assert_eq!(model.used, 1_200);
        // A pair that tripped is charged for what it spent.
        let mut model = Work::new(MAX_MODEL_WORK);
        let mut p = Work::new(5);
        assert!(p.tick(9).is_err());
        let _ = model.charge(&p);
        assert_eq!(model.used, 9);
        assert_eq!(MAX_FILE_PAIR_WORK, 64 << 20);
        assert_eq!(MAX_MODEL_WORK, 256 << 20);
    }

    #[test]
    fn the_similar_pass_charges_for_each_clause_it_scores() {
        // 32 by 32 clauses of 32 words, none equal: 1,024 pairs, all scored. At
        // 64 steps each that is 65,536 units, more than everything else does.
        let make = |tag: &str| {
            (0..32)
                .map(|i| format!("{} {tag}{i}\n\n", words("c", 1..=31)))
                .collect::<String>()
        };
        let (b, h) = (parsed(&make("b")), parsed(&make("h")));
        let mut w = Work::new(MAX_FILE_PAIR_WORK);
        let m = match_clauses(&b.input(), &h.input(), &mut w).expect("matches");
        assert_eq!(m.pairs.len(), 32);
        assert!(w.used >= 60_000, "{}", w.used);
    }

    // ---- tokens and the Dice score -----------------------------------------

    #[test]
    fn tokens_are_the_distinct_lower_cased_words_as_a_sorted_set() {
        let a = tokens("Alpha alpha ALPHA, beta! Straße 42");
        assert_eq!(a.set.len(), 4);
        assert!(a.set.windows(2).all(|w| w[0] < w[1]));
        assert!(!a.sketched);
        assert_eq!(tokens("beta alpha").set, tokens("Alpha, BETA").set);
        assert!(tokens("").set.is_empty());
        assert!(tokens("*** --- ???").set.is_empty());
        // A word in other scripts is a word.
        assert!(tokens("日本語 текст").set.len() >= 2);
    }

    #[test]
    fn a_set_over_128_words_is_a_sketch_of_its_128_smallest_hashes() {
        let few = tokens(&words("w", 1..=128));
        assert_eq!((few.set.len(), few.sketched), (128, false));
        let many = tokens(&words("w", 1..=1_000));
        assert_eq!((many.set.len(), many.sketched), (128, true));
        // The 128 smallest of the 129 of a set one word longer than the limit.
        let one_over = tokens(&words("w", 1..=129));
        assert!(one_over.sketched);
        assert_eq!(one_over.set.len(), 128);
    }

    #[test]
    fn dice_is_two_shared_over_the_sizes_and_rounds_to_thousandths() {
        let t = |s: &str| tokens(s);
        assert_eq!(dice_milli(&t("a b c"), &t("a b c")).0, 1000);
        assert_eq!(dice_milli(&t("a b c"), &t("d e f")).0, 0);
        assert_eq!(dice_milli(&t("a b c d"), &t("a b e f")).0, 500);
        assert_eq!(dice_milli(&t("a b"), &t("a c")).0, 500);
        // 2 * 1 / 3 = 0.6667, rounded.
        assert_eq!(dice_milli(&t("a"), &t("a b")).0, 667);
        // 2 * 1 / 13 = 0.1538.
        assert_eq!(dice_milli(&t("a b c d e f"), &t("a g h i j k l")).0, 154);
        // No words on either side is no evidence.
        assert_eq!(dice_milli(&t(""), &t("")).0, 0);
        assert_eq!(dice_milli(&t(""), &t("a")).0, 0);
    }

    #[test]
    fn the_sketch_estimates_dice_from_the_smallest_128_of_the_union_in_at_most_256_steps() {
        let a = tokens(&words("u", 1..=1_000));
        let b = tokens(&format!("{} {}", words("u", 1..=600), words("v", 1..=400)));
        assert!(a.sketched && b.sketched);
        let (milli, steps) = dice_milli(&a, &b);
        // The estimate, done another way: the 128 smallest of the union of the two
        // sketches, how many of them are in both.
        let union: BTreeSet<u64> = a.set.iter().chain(b.set.iter()).copied().collect();
        let low: Vec<u64> = union.into_iter().take(128).collect();
        let both = low
            .iter()
            .filter(|x| a.set.contains(x) && b.set.contains(x))
            .count() as u64;
        let want = (2000 * both + (128 + both) / 2) / (128 + both);
        assert_eq!(u64::from(milli), want);
        // The exact value is 2 * 600 / 2000 = 0.6.
        assert!((450..=750).contains(&milli), "{milli}");
        assert!(steps <= 256, "{steps}");
        // Without a sketch the same two sets would take 2,000 steps.
        let c = tokens(&words("u", 1..=100));
        let d = tokens(&words("u", 51..=150));
        let (milli, steps) = dice_milli(&c, &d);
        assert_eq!(milli, 500);
        assert!(steps <= 200, "{steps}");
    }

    #[test]
    fn a_sketch_and_a_small_set_are_compared_by_the_smallest_of_the_union() {
        let big = tokens(&words("u", 1..=1_000));
        let small = tokens(&words("u", 1..=50));
        let (milli, steps) = dice_milli(&big, &small);
        // The exact value is 100/1050 = 0.095.
        assert!(milli <= 250, "{milli}");
        assert!(steps <= 256, "{steps}");
    }

    // ---- found by the mutation table ---------------------------------------

    #[test]
    fn p1a_the_same_path_beats_the_votes_of_clauses_that_moved() {
        // `X text.` is in A and in B on both sides, and `Z1` and `Z2` swapped
        // sections. Each section has one vote for the section it was and one for
        // the other: the same path decides, and the equal clauses stay where they
        // were.
        let base = "# A\n\nX text.\n\nZ1 text.\n\n# B\n\nX text.\n\nZ2 text.\n";
        let head = "# A\n\nX text.\n\nZ2 text.\n\n# B\n\nX text.\n\nZ1 text.\n";
        let (b, h, m) = run(base, head);
        assert_eq!(
            got(&b, &h, &m),
            [
                same("# A", BlockExact, InPlace),
                same("X text.", BlockExact, InPlace),
                same("Z2 text.", BlockExact, Moved),
                same("# B", BlockExact, InPlace),
                same("X text.", BlockExact, InPlace),
                same("Z1 text.", BlockExact, Moved),
            ]
        );
        assert!(ix(&m).contains(&(1, 1)) && ix(&m).contains(&(4, 4)));
    }

    #[test]
    fn p2a_a_clause_in_its_own_section_is_taken_before_a_better_one_elsewhere() {
        // The head clause shares 6 of 10 words with the clause in its section
        // (0.6) and 10 of 10 and 11 with one in another section (0.95). The pass
        // inside the sections goes first, so it keeps its section.
        let h1 = words("a", 1..=10);
        let near = format!("{} {}", words("a", 1..=6), words("b", 1..=4));
        let far = format!("{h1} x1");
        let base = format!("# A\n\nAnchor one.\n\n{near}\n\n# C\n\nAnchor two.\n\n{far}\n");
        let head = format!("# A\n\nAnchor one.\n\n{h1}\n\n# C\n\nAnchor two.\n");
        assert_eq!(
            pairs_of(&base, &head),
            [
                same("# A", BlockExact, InPlace),
                same("Anchor one.", BlockExact, InPlace),
                edit(&near, &h1, BlockSimilar, InPlace, 600),
                same("# C", BlockExact, InPlace),
                same("Anchor two.", BlockExact, InPlace),
            ]
        );
    }

    #[test]
    fn p2b_the_index_finds_the_clause_that_the_window_does_not() {
        // 30 clauses in two sections that do not correspond, in the opposite
        // order: the clause at the same rank is far from its partner, and only a
        // word of its own leads to it.
        let para = |k: usize, tail: &str| format!("alpha{k} beta{k} gamma{k}{tail}\n\n");
        let base: String =
            "# U\n\n".to_string() + &(0..30).map(|k| para(k, "")).collect::<String>();
        let head: String =
            "# V\n\n".to_string() + &(0..30).rev().map(|k| para(k, " zeta")).collect::<String>();
        let (_, _, m) = run(&base, &head);
        // Head clause `j + 1` is the one for base clause `30 - j`.
        let want: Vec<(usize, usize)> = (0..30).map(|j| (30 - j, j + 1)).collect();
        assert_eq!(ix(&m), want);
        assert!(
            m.pairs
                .iter()
                .all(|p| (p.via, p.relation, p.score_milli) == (BlockSimilar, Moved, 857))
        );
    }

    #[test]
    fn the_last_tie_is_the_lower_head_clause() {
        // One base clause, two head clauses that are as alike and as far: the
        // lower head wins.
        let base = "Qqqq www.\n\nred green blue yellow orange\n";
        let head = "red green blue yellow pink\n\nZzzz vvv.\n\nred green blue yellow plum\n";
        assert_eq!(
            pairs_of(base, head),
            [edit(
                "red green blue yellow orange",
                "red green blue yellow pink",
                BlockSimilar,
                InPlace,
                800
            )]
        );
    }

    #[test]
    fn select_takes_the_same_section_before_the_nearer_clause_on_equal_scores() {
        let b = parsed("p\n\nq\n\nr\n");
        let (bi, hi) = (b.input(), b.input());
        let mut w = Work::new(1 << 20);
        let cx = Cx {
            bs: build(&bi, &mut w).expect("builds"),
            hs: build(&hi, &mut w).expect("builds"),
            b: &bi,
            h: &hi,
        };
        let cand = |same_section, distance, base, head| Candidate {
            score: 800,
            same_section,
            distance,
            base,
            head,
        };
        let mut taken = |cands: Vec<Candidate>| {
            let mut st = State::new(&cx);
            select(&cx, &mut st, &mut w, cands).expect("selects");
            st.pairs
                .iter()
                .map(|p| (p.base, p.head))
                .collect::<Vec<_>>()
        };
        // The same section first, though the base clause has the higher index.
        assert_eq!(
            taken(vec![cand(false, 1, 0, 1), cand(true, 1, 2, 1)]),
            [(2, 1)]
        );
        // Then the nearer, then the lower base, then the lower head.
        assert_eq!(
            taken(vec![cand(true, 2, 0, 1), cand(true, 1, 2, 1)]),
            [(2, 1)]
        );
        assert_eq!(
            taken(vec![cand(true, 1, 2, 1), cand(true, 1, 0, 1)]),
            [(0, 1)]
        );
        assert_eq!(
            taken(vec![cand(true, 1, 0, 2), cand(true, 1, 0, 1)]),
            [(0, 1)]
        );
        // A better score first, whatever the rest.
        let better = Candidate {
            score: 801,
            ..cand(false, 2, 2, 2)
        };
        assert_eq!(taken(vec![cand(true, 0, 0, 0), better]), [(2, 2), (0, 0)]);
    }

    #[test]
    fn a_label_is_found_before_the_similar_clauses() {
        // The head clause with the lead-in is far from its partner (0.36) and
        // another head clause is near it (0.8): the label goes first.
        let base = "Anchor text.\n\n**Lead.** alpha beta gamma delta\n";
        let head = concat!(
            "Anchor text.\n\n**Lead.** epsilon zeta eta theta alpha\n\n",
            "alpha beta gamma delta epsilon\n"
        );
        assert_eq!(
            pairs_of(base, head),
            [
                same("Anchor text.", BlockExact, InPlace),
                edit(
                    "**Lead.** alpha beta gamma delta",
                    "**Lead.** epsilon zeta eta theta alpha",
                    Label,
                    InPlace,
                    364
                ),
            ]
        );
    }

    /// A text of exactly `len` bytes made of 11 short words that both sides
    /// share, then one long word.
    fn sized(len: usize) -> String {
        let short: Vec<String> = (1..=11).map(|i| format!("l{i:02}")).collect();
        let head = short.join(" ");
        format!("{head} {}", "z".repeat(len - head.len() - 1))
    }

    #[test]
    fn a_lead_in_of_80_bytes_is_a_label_and_one_of_81_is_not() {
        // The two sides share the lead-in (12 words) and have 36 words each of
        // their own: 24/96 = 0.25, over 0.15 and under 0.5.
        let para = |len: usize, tag: char| {
            format!("**{}** {}", sized(len), words(&tag.to_string(), 1..=36))
        };
        let (b, h) = (para(80, 'r'), para(80, 's'));
        assert_eq!(pairs_of(&b, &h), [edit(&b, &h, Label, InPlace, 250)]);
        let (b, h) = (para(81, 'r'), para(81, 's'));
        assert_eq!(pairs_of(&b, &h), no_pairs());
    }

    #[test]
    fn a_first_cell_of_60_bytes_is_a_label_and_one_of_61_is_not() {
        let table = |len: usize, tag: char| {
            format!(
                "| Key | Detail |\n|---|---|\n| {} | {} |\n",
                sized(len),
                words(&tag.to_string(), 1..=36)
            )
        };
        let row = |len: usize, tag: char| {
            format!("| {} | {} |", sized(len), words(&tag.to_string(), 1..=36))
        };
        assert_eq!(
            pairs_of(&table(60, 'r'), &table(60, 's')),
            [
                same("| Key | Detail |", BlockExact, InPlace),
                edit(&row(60, 'r'), &row(60, 's'), Label, InPlace, 250),
            ]
        );
        assert_eq!(
            pairs_of(&table(61, 'r'), &table(61, 's')),
            [same("| Key | Detail |", BlockExact, InPlace)]
        );
    }

    #[test]
    fn a_lead_in_does_not_pair_with_a_cell_of_the_same_name() {
        let base = "**Gate** one two three\n";
        let head = "| Key | Detail |\n|---|---|\n| Gate | one two three |\n";
        assert_eq!(pairs_of(base, head), no_pairs());
    }

    #[test]
    fn sections_correspond_when_they_share_at_least_half_of_the_smaller_one() {
        // Two of four clauses shared: half, so the sections correspond and the
        // headings pair (with no word in common).
        let base = "# A\n\nS1 line.\n\nS2 line.\n\naa1 aa2 aa3\n\nbb1 bb2 bb3\n";
        let head = "# B\n\nS1 line.\n\nS2 line.\n\ncc1 cc2 cc3\n\ndd1 dd2 dd3\n";
        assert_eq!(
            pairs_of(base, head),
            [
                edit("# A", "# B", BlockSimilar, InPlace, 0),
                same("S1 line.", BlockExact, InPlace),
                same("S2 line.", BlockExact, InPlace),
            ]
        );
        // One of three shared is less than half: the clause is moved between
        // sections that do not correspond, and the headings do not pair.
        let base = "# A\n\nS1 line.\n\naa1 aa2 aa3\n\nbb1 bb2 bb3\n";
        let head = "# B\n\nS1 line.\n\ncc1 cc2 cc3\n\ndd1 dd2 dd3\n";
        assert_eq!(pairs_of(base, head), [same("S1 line.", BlockExact, Moved)]);
    }

    #[test]
    fn the_work_is_linear_on_20000_duplicates_inside_corresponding_sections() {
        // Half the clauses of each section are unique and shared, so the sections
        // correspond, and the 9,999 equal ones pair inside them, in order, with a
        // queue, and not flagged.
        let _heavy = heavy();
        let make = |name: char| {
            let mut s = format!("# {name}\n\n");
            for i in 0..10_000 {
                s += &format!("u{i} text\n\n");
            }
            s + &"Dup text.\n\n".repeat(9_999)
        };
        let (b, h) = (parsed(&make('A')), parsed(&make('B')));
        let mut w = Work::new(MAX_FILE_PAIR_WORK);
        let m = match_clauses(&b.input(), &h.input(), &mut w).expect("matches");
        invariants(&b, &h, &m);
        assert_eq!(m.pairs.len(), 20_000);
        assert!(
            m.pairs
                .iter()
                .all(|p| !p.ambiguous && p.relation == InPlace)
        );
        assert!(w.used <= bound(20_000), "{}", w.used);
    }

    #[test]
    fn p0_a_larger_section_claims_before_a_smaller_one_that_has_a_clause_in_common() {
        // The base has two sections on one path: a small one (`T` with `D`) and a
        // large one (`T` with a body and `D`). The head is the large one. The
        // large one pairs first and takes its own `D`; the small one is left.
        let base = "# T\n\n## D\n\nd text\n\n# T\n\nbig body\n\n## D\n\nd text\n";
        let head = "# T\n\nbig body\n\n## D\n\nd text\n";
        let (b, h, m) = run(base, head);
        invariants(&b, &h, &m);
        assert_eq!(ix(&m), [(3, 0), (4, 1), (5, 2), (6, 3)]);
        assert!(m.pairs.iter().all(|p| p.via == SectionExact));
    }

    #[test]
    fn p2b_the_window_finds_a_clause_whose_words_are_all_over_the_cap() {
        // Ten words, and 40 base clauses of nine of them (each word is in 36
        // clauses, over the cap of 32, so none is looked up). The head clause has
        // the words of the base clause 3: only the window finds it.
        let pool: Vec<String> = (0..10).map(|i| format!("p{i}")).collect();
        let clause = |omit: usize, turn: usize| {
            let mut v: Vec<&str> = pool
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != omit)
                .map(|(_, w)| w.as_str())
                .collect();
            v.rotate_left(turn % 9);
            v.join(" ")
        };
        let base: String = "# U\n\n".to_string()
            + &(0..40)
                .map(|k| format!("{}\n\n", clause(k % 10, k)))
                .collect::<String>();
        let head = format!("# V\n\n{}\n", clause(3, 7));
        let (b, h, m) = run(&base, &head);
        invariants(&b, &h, &m);
        // Base clause 3 is at index 4, after the heading.
        assert_eq!(ix(&m), [(4, 1)]);
        assert_eq!(m.pairs[0].via, BlockSimilar);
        assert_eq!(m.pairs[0].score_milli, 999);
    }

    #[test]
    fn p2b_the_index_scan_is_charged_for_the_list_of_each_word() {
        // One word in 30 base clauses and in one head clause. The counter after
        // the match is a fixed number, and the 30 units of the list of `shared` are in it.
        let base: String = "# U\n\n".to_string()
            + &(0..30)
                .map(|k| format!("shared u{k}a u{k}b u{k}c\n\n"))
                .collect::<String>();
        let head = "# V\n\nshared v1 v2 v3\n";
        let (b, h) = (parsed(&base), parsed(head));
        let mut w = Work::new(MAX_FILE_PAIR_WORK);
        let m = match_clauses(&b.input(), &h.input(), &mut w).expect("matches");
        assert!(m.pairs.is_empty());
        assert_eq!(w.used, 2204);
    }

    // ---- many clauses: the work is linear ----------------------------------

    /// The bound on work: `C * n * (log2 n + 1)`, for `n` clauses on the larger
    /// side. Measured on the cases below, `work.used / (n * (log2 n + 1))` is
    /// 5.7 (20,000 siblings), 7.5 (100,000 identical clauses), 7.6 (30,000
    /// duplicates), 8.0 (30,000 identical sections) and 31.9 (20,000 near equal
    /// paragraphs, which are scored). 40 leaves a quarter above the worst; a loop
    /// that is quadratic in a hundred thousand clauses is hundreds of times over.
    const C: u64 = 40;

    fn bound(n: usize) -> u64 {
        let n = n as u64;
        C * n * u64::from(u64::BITS - n.leading_zeros())
    }

    /// `n` copies of the clauses of `p`, one after the other: the ranges all
    /// point into the one text.
    fn repeated(p: &Parsed, n: usize) -> Vec<Clause> {
        let mut v = Vec::with_capacity(n * p.clauses.items.len());
        for _ in 0..n {
            v.extend(p.clauses.items.iter().cloned());
        }
        v
    }

    fn match_slices(b: &Parsed, bc: &[Clause], h: &Parsed, hc: &[Clause]) -> (Matching, u64) {
        let bi = SideInput {
            clauses: bc,
            text: &b.text,
        };
        let hi = SideInput {
            clauses: hc,
            text: &h.text,
        };
        let mut w = Work::new(MAX_FILE_PAIR_WORK);
        let m = match_clauses(&bi, &hi, &mut w).expect("matches");
        (m, w.used)
    }

    #[test]
    fn the_work_is_linear_on_30000_identical_sections() {
        let _heavy = heavy();
        let unit = parsed("# Same\n\nSame text.\n");
        let n = 30_000;
        let base = repeated(&unit, n);
        let head = repeated(&unit, n + 1);
        let (m, used) = match_slices(&unit, &base, &unit, &head);
        assert_eq!(m.pairs.len(), 2 * n);
        assert!(
            m.pairs
                .iter()
                .all(|p| p.via == SectionExact && p.relation == InPlace)
        );
        assert!(m.pairs.iter().all(|p| p.base == p.head && p.text_equal));
        assert!(
            used <= bound(2 * n + 2),
            "{used} units for {} clauses",
            2 * n
        );
        assert!(used >= (2 * n) as u64, "{used}");
    }

    #[test]
    fn the_work_is_linear_on_100000_identical_clauses() {
        let _heavy = heavy();
        let unit = parsed("Same text.\n");
        let n = 100_000;
        let base = repeated(&unit, n);
        let head = repeated(&unit, n + 1);
        let (m, used) = match_slices(&unit, &base, &unit, &head);
        assert_eq!(m.pairs.len(), n);
        assert!(m.pairs.iter().all(|p| p.base == p.head && p.text_equal));
        assert!(used <= bound(n + 1), "{used} units for {n} clauses");
        assert!(used >= n as u64, "{used}");
    }

    #[test]
    fn the_work_is_linear_on_30000_duplicates_that_pair_by_order() {
        // The sections do not correspond, so the duplicates go through the pass
        // that pairs by order.
        let _heavy = heavy();
        let b = parsed("# A\n\nDup.\n");
        let h = parsed("# C\n\nDup.\n");
        let n = 30_000;
        let bc: Vec<Clause> = std::iter::once(b.clauses.items[0].clone())
            .chain(std::iter::repeat_n(b.clauses.items[1].clone(), n))
            .collect();
        let hc: Vec<Clause> = std::iter::once(h.clauses.items[0].clone())
            .chain(std::iter::repeat_n(h.clauses.items[1].clone(), n + 3))
            .collect();
        let (m, used) = match_slices(&b, &bc, &h, &hc);
        assert_eq!(m.pairs.len(), n);
        assert!(m.pairs.iter().all(|p| p.ambiguous));
        assert!(used <= bound(n + 3), "{used}");
    }

    #[test]
    fn the_work_is_linear_on_20000_siblings_under_one_heading() {
        let _heavy = heavy();
        let make = |changed: bool| {
            let mut s = String::from("# H\n\n");
            for i in 0..MAX_CLAUSES_MINUS_1 {
                if changed && i == 7 {
                    s += "p7 text edited\n\n";
                } else {
                    s += &format!("p{i} text\n\n");
                }
            }
            s
        };
        let (base, head) = (make(false), make(true));
        assert!(base.len() <= MAX_MARKDOWN_SIDE_BYTES);
        let (b, h, m) = run(&base, &head);
        assert_eq!(b.clauses.items.len(), 20_000);
        assert_eq!(m.pairs.len(), 20_000);
        let mut w = Work::new(MAX_FILE_PAIR_WORK);
        match_clauses(&b.input(), &h.input(), &mut w).expect("matches");
        assert!(w.used <= bound(20_000), "{}", w.used);
        let odd: Vec<&Pair> = m.pairs.iter().filter(|p| !p.text_equal).collect();
        assert_eq!(odd.len(), 1);
    }

    const MAX_CLAUSES_MINUS_1: usize = 19_999;

    #[test]
    fn the_work_is_linear_when_the_same_paragraph_is_there_1000_times() {
        let _heavy = heavy();
        let one = "The same paragraph, again and again.\n\n";
        for (nb, nh) in [(1000, 1000), (1000, 999), (999, 1001)] {
            let (b, h, m) = run(&one.repeat(nb), &one.repeat(nh));
            assert_eq!(m.pairs.len(), nb.min(nh));
            assert!(
                m.pairs
                    .iter()
                    .all(|p| p.base == p.head && p.relation == InPlace)
            );
            let mut w = Work::new(MAX_FILE_PAIR_WORK);
            match_clauses(&b.input(), &h.input(), &mut w).expect("matches");
            assert!(w.used <= bound(nb.max(nh)), "{}", w.used);
        }
        // And the same paragraph in 1,000 sections of one name.
        let sec = "## Same name\n\nThe same paragraph, again and again.\n\n";
        let (b, h, m) = run(&sec.repeat(1000), &sec.repeat(1000));
        assert_eq!(m.pairs.len(), 2000);
        let mut w = Work::new(MAX_FILE_PAIR_WORK);
        match_clauses(&b.input(), &h.input(), &mut w).expect("matches");
        assert!(w.used <= bound(2000), "{}", w.used);
    }

    #[test]
    fn the_work_is_linear_on_20000_near_equal_paragraphs_each_changed() {
        // A frame of 6 words and one word of their own, all changed in the
        // head: every score is 0.857 against the clause of the same place and
        // the clauses around it, and the place decides.
        let _heavy = heavy();
        let make = |tag: char| {
            let mut s = String::from("# H\n\n");
            for i in 0..MAX_CLAUSES_MINUS_1 {
                s += &format!("a b c d e f {tag}{i}\n\n");
            }
            s
        };
        let (base, head) = (make('u'), make('v'));
        assert!(base.len() <= MAX_MARKDOWN_SIDE_BYTES && head.len() <= MAX_MARKDOWN_SIDE_BYTES);
        let (b, h) = (parsed(&base), parsed(&head));
        let mut w = Work::new(MAX_FILE_PAIR_WORK);
        let m = match_clauses(&b.input(), &h.input(), &mut w).expect("matches");
        invariants(&b, &h, &m);
        assert_eq!(m.pairs.len(), 20_000);
        let body: Vec<&Pair> = m.pairs.iter().filter(|p| p.base > 0).collect();
        assert!(
            body.iter()
                .all(|p| p.base == p.head && p.score_milli == 857)
        );
        assert!(w.used <= bound(20_000), "{}", w.used);
        assert!(w.used < MAX_FILE_PAIR_WORK / 4, "{}", w.used);
    }

    // ---- the repo's own documents ------------------------------------------

    const SPEC: &str = "docs/superpowers/specs/2026-12-19-review-tool-design.md";

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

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

    /// The Markdown of the repo that fits a side, with the path.
    fn own_documents() -> Vec<(PathBuf, String)> {
        let root = repo_root();
        let mut files = Vec::new();
        markdown_files(&root.join("docs"), &mut files);
        for e in std::fs::read_dir(&root).expect("reads the root") {
            let p = e.expect("entry").path();
            if p.is_file() && p.extension().is_some_and(|e| e == "md") {
                files.push(p);
            }
        }
        let docs: Vec<_> = files
            .into_iter()
            .filter_map(|p| {
                let t = std::fs::read_to_string(&p).expect("reads UTF-8");
                (t.len() <= MAX_MARKDOWN_SIDE_BYTES && parse_markdown(&t).is_ok()).then_some((p, t))
            })
            .collect();
        assert!(docs.len() > 20, "found only {} files", docs.len());
        docs
    }

    #[test]
    fn a_document_matched_with_itself_pairs_every_clause_in_place() {
        let _heavy = heavy();
        let mut section_exact = 0usize;
        let mut total = 0usize;
        for (p, text) in own_documents() {
            let s = parsed(&text);
            let mut w = Work::new(MAX_FILE_PAIR_WORK);
            let m = match_clauses(&s.input(), &s.input(), &mut w).expect("matches");
            invariants(&s, &s, &m);
            let n = s.clauses.items.len();
            assert_eq!(m.pairs.len(), n, "{p:?}");
            for (i, pr) in m.pairs.iter().enumerate() {
                assert_eq!((pr.base, pr.head), (i, i), "{p:?}");
                assert_eq!(pr.relation, InPlace, "{p:?}");
                assert_eq!(pr.score_milli, 1000, "{p:?}");
                assert!(pr.text_equal && !pr.ambiguous, "{p:?}");
            }
            section_exact += m.pairs.iter().filter(|p| p.via == SectionExact).count();
            total += n;
        }
        // The whole document is one subtree, so all of it is paired by P0.
        assert_eq!(section_exact, total);
        assert!(total > 1000);
    }

    #[test]
    fn a_document_and_a_copy_with_one_paragraph_edited_have_one_pair_that_is_not_equal() {
        let _heavy = heavy();
        let mut edited_files = 0;
        for (p, text) in own_documents() {
            let s = parsed(&text);
            // The first paragraph of 5 words or more whose text is not repeated.
            let target = s.clauses.items.iter().enumerate().find(|(_, c)| {
                c.kind == super::super::markdown::BlockKind::Paragraph
                    && s.text
                        .get(c.range.clone())
                        .is_some_and(|t| t.split_whitespace().count() >= 5)
                    && s.clauses
                        .items
                        .iter()
                        .filter(|o| o.text_digest == c.text_digest)
                        .count()
                        == 1
            });
            let Some((_, c)) = target else { continue };
            let mut head = text.clone();
            head.insert_str(c.range.end, " zzedit");
            let h = parsed(&head);
            let mut w = Work::new(MAX_FILE_PAIR_WORK);
            let m = match_clauses(&s.input(), &h.input(), &mut w).expect("matches");
            invariants(&s, &h, &m);
            let odd: Vec<&Pair> = m.pairs.iter().filter(|p| !p.text_equal).collect();
            assert_eq!(odd.len(), 1, "{p:?}: {odd:?}");
            assert!(matches!(odd[0].via, BlockSimilar | Label), "{p:?}");
            assert!(
                odd[0].score_milli >= 500 && odd[0].score_milli < 1000,
                "{p:?}"
            );
            assert_eq!(h.clauses.items.len(), s.clauses.items.len(), "{p:?}");
            assert_eq!(m.pairs.len(), s.clauses.items.len(), "{p:?}");
            edited_files += 1;
        }
        assert!(edited_files > 20, "{edited_files}");
    }
}
