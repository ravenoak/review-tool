//! Changed symbols: which definitions a file's hunks change (R76, ADR 0025).
//!
//! The input is the `Symbols` of each side that parsed clean and the line
//! ranges of the file's hunks on both sides. The output says, for each changed
//! definition, which hunks changed it and how sure that link is (`Via`).
//!
//! The rule, on whole lines:
//!
//! * A definition of the new side is changed when a hunk's new lines overlap it,
//!   or, for a hunk with no new lines (a pure deletion), when the insertion point
//!   lies strictly inside it (`first_row < start <= last_row`).
//! * A definition of the old side is changed, as `Removed`, when a hunk's old
//!   lines overlap it and its (kind, name) is absent from the new side.
//! * Of the definitions a hunk overlaps, the innermost wins. An enclosing one
//!   counts only when the hunk covers all its lines or touches its first line
//!   or the lines of its header (`Via::Overlap` when it covers it, else
//!   `Via::Header`).
//! * A hunk that overlaps no definition but lies directly before one, with only
//!   decoration (a comment, an attribute, a decorator) and blank lines between,
//!   and is itself only such lines, is tied to that definition (`Via::Decoration`).
//!
//! The walk over hunks and definitions is one merge over rows sorted ascending,
//! never a loop of hunks over definitions. The definitions that contain a row
//! are a chain, kept as a stack; a hunk takes only the top of it (the innermost)
//! and the members whose header the hunk touches, and those are listed
//! in a separate vector that drops a member for good once the hunks have
//! passed its header. Each definition and each hunk is therefore visited a
//! bounded number of times, and the work is linear in their sum and the output.
//! The output is capped at `MAX_LINKS` (hunk, definition) links.
use std::rc::Rc;

use super::language::Language;
use super::moves::Side;
use super::symbols::{Def, SymKind, Symbols};
use super::whitespace::line_starts;

/// How a hunk is tied to a definition (R76, R77). `Overlap` is a fact of the
/// parse: the hunk lies on the definition's own lines. `Header` and
/// `Decoration` are rules, so the `defines` edge made from them is approximate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    Overlap,
    Header,
    Decoration,
}

/// What happened to a changed definition (R76).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SymState {
    Added,
    Removed,
    Modified,
}

/// The line ranges of one hunk of a file, on both sides, 0-based. A side with
/// `len` 0 has no lines in the hunk; `start` is then the insertion point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HunkRange {
    /// The hunk's number in the file's own list.
    pub index: u32,
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
}

/// One changed definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Changed {
    /// The index in `Symbols::defs` of `side`.
    pub def: u32,
    /// `Added` is the new blob, `Removed` the old one.
    pub side: Side,
    pub state: SymState,
    /// The hunks that changed it, by `HunkRange::index`, in order.
    pub hunks: Vec<(u32, Via)>,
}

/// What `changed_symbols` found: the new-side definitions in definition order,
/// then the removed ones in definition order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    pub changed: Vec<Changed>,
    /// The cap on (hunk, definition) links was reached and later links were
    /// dropped.
    pub cut: bool,
    /// A definition of either side had no name or a name over `MAX_NAME_BYTES`
    /// and was skipped (`symbols_names`): a change to it is not in `changed`.
    pub names_skipped: bool,
}

impl Changes {
    /// Whether definition `def` of the new side is a changed symbol (R76). The
    /// new-side entries come first and in definition order, so it is a binary
    /// search over them.
    pub(crate) fn new_side_has(&self, def: u32) -> bool {
        let new_side = self.changed.partition_point(|c| c.side != Side::Removed);
        self.changed[..new_side]
            .binary_search_by_key(&def, |c| c.def)
            .is_ok()
    }

    /// How many (hunk, definition) links there are.
    pub(crate) fn links(&self) -> usize {
        self.changed.iter().map(|c| c.hunks.len()).sum()
    }
}

/// The changed symbols of one file of the model, kept for the node stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileChanged {
    /// The file's index in the model.
    pub file: u32,
    /// The model's index of the file's first hunk: `Changed::hunks` hold the
    /// file's own numbers.
    pub hunk_base: u32,
    pub lang: Language,
    /// Shared by every path that holds the same pair of blobs.
    pub changes: Rc<Changes>,
    /// The symbols each `Changed::def` indexes, of the side that parsed clean.
    pub old_symbols: Option<Rc<Symbols>>,
    pub new_symbols: Option<Rc<Symbols>>,
    /// The bytes of each side, which the names of `Def::name` index.
    pub old_src: Rc<Vec<u8>>,
    pub new_src: Rc<Vec<u8>>,
    /// An index of the pair was cut at the record cap: `uses_records` when the
    /// model has a changed name (R78).
    pub idents_cut: bool,
}

/// The most (hunk, definition) links one file may have (R76), and the most one
/// model may have in all. Past either no more are made and `Changes::cut` is
/// set (`symbols_links`). A hunk deep inside definitions that have
/// no body, nested 30,000 deep, ties every one of them.
pub(crate) const MAX_LINKS: usize = 1_000_000;

/// The most links the files of one model may have together (R76).
pub(crate) const MAX_MODEL_LINKS: usize = 2_000_000;

/// The definitions of the new side that the hunks change, then the removed ones
/// of the old side (R76). A side that is `None` has no symbols: it did not parse
/// clean, its walk passed the cap, or the file has no such side. Then:
///
/// * a new side that is `None` while `new_src` is not empty (it did not parse)
///   gives no removed symbol: whether a name is gone is unknown;
/// * an old side that is `None` while `old_src` is not empty gives `Modified`
///   for every changed definition: whether it is new is unknown.
///
/// With `new_src` empty the file has no new side and every overlapped old
/// definition is removed. At most `room` links are made, and never more than
/// `MAX_LINKS`; the model's budget is the caller's. The hunks need not be sorted or disjoint: a range is
/// clipped to start after the one before it, and a range that is clipped away
/// is dropped.
pub(crate) fn changed_symbols(
    lang: Language,
    old: Option<&Symbols>,
    new: Option<&Symbols>,
    old_src: &[u8],
    new_src: &[u8],
    hunks: &[HunkRange],
    room: usize,
) -> Changes {
    let mut out = Changes {
        names_skipped: old.is_some_and(|s| s.names_skipped) || new.is_some_and(|s| s.names_skipped),
        ..Changes::default()
    };
    let mut budget = room.min(MAX_LINKS);
    if let Some(ns) = new {
        // A pure deletion has no new lines and still has an insertion point.
        let rows = normalize(
            hunks
                .iter()
                .filter(|h| h.new_len > 0 || h.old_len > 0)
                .map(|h| Row::new(h.index, h.new_start, h.new_len, h.old_start, h.old_len)),
        );
        let mut picks = Picks::new(budget, &|_| true);
        let missed = select(&ns.defs, &rows, &mut picks);
        attach(
            lang,
            &ns.defs,
            &rows,
            &missed,
            (old_src, new_src),
            &mut picks,
        );
        budget = budget.saturating_sub(picks.links.len());
        out.cut |= picks.cut;
        // Only built when there is something to look up.
        let old_keys = old
            .filter(|_| !picks.links.is_empty())
            .map(|o| Keys::new(&o.defs, old_src));
        let state = |d: &Def| match &old_keys {
            Some(k) if k.has(d.kind, name_of(new_src, d)) => SymState::Modified,
            Some(_) => SymState::Added,
            // No old symbols: a new file, or an old side that is unknown.
            None if old_src.is_empty() => SymState::Added,
            None => SymState::Modified,
        };
        out.changed
            .extend(group(picks.links, Side::Added, &ns.defs, state));
    }
    if let Some(os) = old {
        // `Some(keys)`: removed when the pair is not in them. `None`: the file
        // has no new side, so every one is. Unknown: the new side did not parse.
        let gone = match new {
            Some(ns) => Some(Some(Keys::new(&ns.defs, new_src))),
            None if new_src.is_empty() => Some(None),
            None => None,
        };
        if let Some(gone) = gone {
            let rows = normalize(
                hunks
                    .iter()
                    .filter(|h| h.old_len > 0)
                    .map(|h| Row::new(h.index, h.old_start, h.old_len, 0, 0)),
            );
            let removed = |def: usize| {
                os.defs.get(def).is_some_and(|d| match &gone {
                    Some(k) => !k.has(d.kind, name_of(old_src, d)),
                    None => true,
                })
            };
            let mut picks = Picks::new(budget, &removed);
            select(&os.defs, &rows, &mut picks);
            out.cut |= picks.cut;
            out.changed
                .extend(group(picks.links, Side::Removed, &os.defs, |_| {
                    SymState::Removed
                }));
        }
    }
    out
}

/// The rows of one hunk on one side: half-open, 0-based. `start == end` is a
/// pure deletion at `start`.
#[derive(Debug, Clone, Copy)]
struct Row {
    index: u32,
    start: u64,
    end: u64,
    /// The old lines of the hunk, for the decoration check of a new-side row.
    old_start: u64,
    old_len: u64,
}

impl Row {
    fn new(index: u32, start: u32, len: u32, old_start: u32, old_len: u32) -> Row {
        let start = u64::from(start);
        Row {
            index,
            start,
            end: start + u64::from(len),
            old_start: u64::from(old_start),
            old_len: u64::from(old_len),
        }
    }
}

/// The rows sorted by start, each clipped to begin where the one before ends. A
/// row that had lines and has none left is dropped.
fn normalize(rows: impl Iterator<Item = Row>) -> Vec<Row> {
    let mut rows: Vec<Row> = rows.collect();
    rows.sort_by_key(|r| (r.start, r.index));
    let mut edge = 0u64;
    let mut out = Vec::with_capacity(rows.len());
    for mut r in rows {
        let had_lines = r.end > r.start;
        r.start = r.start.max(edge);
        r.end = r.end.max(r.start);
        if had_lines && r.end == r.start {
            continue;
        }
        edge = r.end;
        out.push(r);
    }
    out
}

/// The (definition, hunk, via) links, up to a cap.
struct Picks<'a> {
    links: Vec<(u32, u32, Via)>,
    cap: usize,
    cut: bool,
    /// Whether a definition may be linked at all: the old side keeps only the
    /// removed ones, and one that is not removed must not spend room.
    keep: &'a dyn Fn(usize) -> bool,
    /// How many candidates `keep` turned away. They cost time though they make
    /// no link, so they are bounded by `MAX_LINKS` too and then count as a cut.
    turned_away: usize,
}

impl<'a> Picks<'a> {
    fn new(cap: usize, keep: &'a dyn Fn(usize) -> bool) -> Picks<'a> {
        Picks {
            links: Vec::new(),
            cap,
            cut: false,
            keep,
            turned_away: 0,
        }
    }

    fn push(&mut self, def: usize, hunk: u32, via: Via) {
        if !(self.keep)(def) {
            self.turned_away += 1;
            self.cut |= self.turned_away >= MAX_LINKS;
            return;
        }
        if self.links.len() >= self.cap {
            self.cut = true;
        } else {
            self.links
                .push((u32::try_from(def).unwrap_or(u32::MAX), hunk, via));
        }
    }
}

fn first(d: &Def) -> u64 {
    u64::from(d.first_row)
}

fn last(d: &Def) -> u64 {
    u64::from(d.last_row)
}

/// The last row of the header: from the first row to the line that holds the
/// opening of the body, and never past the definition.
fn header_end(d: &Def) -> u64 {
    (first(d) + u64::from(d.header_rows.saturating_sub(1))).min(last(d))
}

/// Pushes the definitions each row changes, and returns the positions of the
/// rows that changed none.
///
/// `defs` is in the order of the walk: by start byte, so by first row, with an
/// enclosing definition before the ones inside it. The rows are sorted and
/// disjoint. With a hunk of rows `[s, e)`:
///
/// * the definitions that start inside it are the run `defs[p..q]`: all of them
///   are changed, since the hunk touches their first line; one that holds the
///   next one of the run and is not covered by the hunk is tied by `Header`;
/// * the definitions that start before it and reach it are the chain on `stack`
///   (they are nested, so the innermost is the top). The top is the innermost
///   overlapped definition when no definition of the run lies inside it: that is
///   an `Overlap`. Every other member is tied by `Header` when its header
///   reaches the hunk, which `live` lists. A header ends before the definitions
///   in the body begin, so `live` is the top in nearly every file; a definition
///   with no body has its whole extent as header, and then it can be long.
fn select(defs: &[Def], rows: &[Row], picks: &mut Picks) -> Vec<usize> {
    let mut missed = Vec::new();
    // `defs[..p]` start before the row; `defs[p..q]` start inside it.
    let (mut p, mut q) = (0usize, 0usize);
    let mut stack: Vec<usize> = Vec::new();
    let mut live: Vec<usize> = Vec::new();
    for (pos, r) in rows.iter().enumerate() {
        // Past the cap nothing more is linked, and nothing is left to the
        // decoration rule either.
        if picks.cut {
            break;
        }
        let before = picks.links.len();
        while let Some(def) = defs.get(p).filter(|d| first(d) < r.start) {
            while stack
                .last()
                .and_then(|&t| defs.get(t))
                .is_some_and(|t| t.end_byte <= def.start_byte)
            {
                stack.pop();
            }
            stack.push(p);
            if header_end(def) >= r.start {
                live.push(p);
            }
            p += 1;
        }
        // A definition that ended before this row ends before every later one.
        while stack
            .last()
            .and_then(|&t| defs.get(t))
            .is_some_and(|t| last(t) < r.start)
        {
            stack.pop();
        }
        live.retain(|&x| defs.get(x).is_some_and(|d| header_end(d) >= r.start));
        q = q.max(p);
        while defs.get(q).is_some_and(|d| first(d) < r.end) {
            q += 1;
        }
        for (k, def) in defs.get(p..q).unwrap_or_default().iter().enumerate() {
            let x = p + k;
            let holds_next =
                x + 1 < q && defs.get(x + 1).is_some_and(|c| c.start_byte < def.end_byte);
            let via = if !holds_next || last(def) < r.end {
                Via::Overlap
            } else {
                Via::Header
            };
            picks.push(x, r.index, via);
        }
        let mut innermost = None;
        if let Some((t, def)) = stack.last().and_then(|&t| defs.get(t).map(|d| (t, d))) {
            let holds_run = p < q && defs.get(p).is_some_and(|c| c.start_byte < def.end_byte);
            if !holds_run {
                picks.push(t, r.index, Via::Overlap);
                innermost = Some(t);
            }
        }
        for &x in &live {
            if Some(x) != innermost {
                picks.push(x, r.index, Via::Header);
            }
        }
        if picks.links.len() == before && !picks.cut {
            missed.push(pos);
        }
    }
    missed
}

/// Whether a line is decoration or blank, by its text (R76). Only whole lines
/// that begin with a comment, an attribute or a decorator count: Rust `//`,
/// `/*`, `*/`, `#[` and `#![`; Python `#`, and `@` followed by a letter or `_`.
/// A bare `*` does not (it starts a dereference or a product), and `@ b` does
/// not (it continues a matrix product). The lines inside a multi-line attribute
/// or comment that do not begin so do not count, which ties fewer hunks, never
/// more. Known limit: a line inside a multi-line string that begins with `#` or
/// `//`, directly before a definition, is taken for a comment.
fn is_decoration(lang: Language, line: &[u8]) -> bool {
    let t = line.trim_ascii();
    let any = |starts: &[&[u8]]| starts.iter().any(|s| t.starts_with(s));
    t.is_empty()
        || match lang {
            Language::Rust => any(&[b"//", b"/*", b"*/", b"#[", b"#!["]),
            Language::Python => {
                t.starts_with(b"#")
                    || t.strip_prefix(b"@")
                        .and_then(<[u8]>::first)
                        .is_some_and(|&c| c.is_ascii_alphabetic() || c == b'_')
            }
        }
}

/// The lines of a source, by row.
struct Lines<'a> {
    src: &'a [u8],
    starts: Vec<u32>,
}

impl<'a> Lines<'a> {
    fn new(src: &'a [u8]) -> Lines<'a> {
        Lines {
            src,
            starts: line_starts(src),
        }
    }

    /// The bytes of a row, `None` past the last one.
    fn row(&self, row: u64) -> Option<&'a [u8]> {
        let row = usize::try_from(row).ok()?;
        let from = *self.starts.get(row)? as usize;
        let to = self
            .starts
            .get(row + 1)
            .map_or(self.src.len(), |&n| n as usize);
        self.src.get(from..to)
    }
}

/// Ties each row in `missed` to the next definition when only decoration and
/// blank lines lie between (R76): the lines of the hunk on both sides must be
/// such lines as well, so a changed import right before a function is not the
/// function's. The run of such lines before a definition is read once, going
/// back from the definition and stopping at the last row of any definition
/// before it: the runs of two definitions do not overlap, so the work is linear.
fn attach(
    lang: Language,
    defs: &[Def],
    rows: &[Row],
    missed: &[usize],
    (old_src, new_src): (&[u8], &[u8]),
    picks: &mut Picks,
) {
    if missed.is_empty() {
        return;
    }
    let new_lines = Lines::new(new_src);
    let mut old_lines: Option<Lines> = None;
    // The greatest last row of the definitions before each one, computed once.
    let mut reach_of: Option<Vec<u64>> = None;
    // `(definition, first row of its run)` for the last one looked at: the
    // missed rows come in order, so the definition never goes back.
    let mut memo: Option<(usize, u64)> = None;
    for &pos in missed {
        let Some(r) = rows.get(pos) else { continue };
        let n = defs.partition_point(|d| first(d) < r.end);
        let Some(next) = defs.get(n) else { break };
        let run = match memo {
            Some((k, run)) if k == n => run,
            _ => {
                let ceiling = reach_of.get_or_insert_with(|| {
                    let mut top = 0u64;
                    defs.iter()
                        .map(|d| {
                            let before = top;
                            top = top.max(last(d) + 1);
                            before
                        })
                        .collect()
                });
                let floor = ceiling.get(n).copied().unwrap_or(0);
                let mut run = first(next);
                while run > floor
                    && new_lines
                        .row(run - 1)
                        .is_some_and(|l| is_decoration(lang, l))
                {
                    run -= 1;
                }
                memo = Some((n, run));
                run
            }
        };
        if run > r.start {
            continue;
        }
        if r.old_len > 0 {
            let old = old_lines.get_or_insert_with(|| Lines::new(old_src));
            let all = (r.old_start..r.old_start.saturating_add(r.old_len))
                .all(|row| old.row(row).is_some_and(|l| is_decoration(lang, l)));
            if !all {
                continue;
            }
        }
        picks.push(n, r.index, Via::Decoration);
    }
}

/// The definitions of a side by (kind, name bytes), sorted, for lookup.
struct Keys<'a> {
    defs: &'a [Def],
    src: &'a [u8],
    order: Vec<u32>,
}

/// The bytes of a definition's name, empty if the range is not in the source.
fn name_of<'a>(src: &'a [u8], d: &Def) -> &'a [u8] {
    src.get(d.name.start as usize..d.name.end as usize)
        .unwrap_or_default()
}

impl<'a> Keys<'a> {
    fn new(defs: &'a [Def], src: &'a [u8]) -> Keys<'a> {
        let mut keys = Keys {
            defs,
            src,
            order: (0..defs.len())
                .map(|i| u32::try_from(i).unwrap_or(u32::MAX))
                .collect(),
        };
        let mut order = std::mem::take(&mut keys.order);
        order.sort_by(|&a, &b| keys.key(a).cmp(&keys.key(b)));
        keys.order = order;
        keys
    }

    fn key(&self, i: u32) -> (SymKind, &'a [u8]) {
        self.defs
            .get(i as usize)
            .map_or((SymKind::Function, &[][..]), |d| {
                (d.kind, name_of(self.src, d))
            })
    }

    fn has(&self, kind: SymKind, name: &[u8]) -> bool {
        self.order
            .binary_search_by(|&i| self.key(i).cmp(&(kind, name)))
            .is_ok()
    }
}

/// The links as one `Changed` for each definition, in definition order and with
/// the hunks in order.
fn group(
    mut links: Vec<(u32, u32, Via)>,
    side: Side,
    defs: &[Def],
    state: impl Fn(&Def) -> SymState,
) -> Vec<Changed> {
    links.sort_by_key(|&(def, hunk, _)| (def, hunk));
    let mut out: Vec<Changed> = Vec::new();
    for (def, hunk, via) in links {
        match out.last_mut() {
            Some(c) if c.def == def => c.hunks.push((hunk, via)),
            _ => {
                let Some(d) = defs.get(def as usize) else {
                    continue;
                };
                out.push(Changed {
                    def,
                    side,
                    state: state(d),
                    hunks: vec![(hunk, via)],
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::linediff::diff_lines;
    use crate::model::facts::walk_cap;
    use crate::model::symbols::{self, Def, SymKind};
    use crate::parse::{Limits, Parsers, Verdict};

    /// `changed_symbols` with all the room of one file.
    fn changed_symbols(
        lang: Language,
        old: Option<&Symbols>,
        new: Option<&Symbols>,
        old_src: &[u8],
        new_src: &[u8],
        hunks: &[HunkRange],
    ) -> Changes {
        super::changed_symbols(lang, old, new, old_src, new_src, hunks, MAX_LINKS)
    }

    const RS: Language = Language::Rust;
    const PY: Language = Language::Python;

    /// The symbols of `src`, or `None` if it does not parse clean.
    fn parse(lang: Language, src: &str) -> Option<Symbols> {
        let bytes = src.as_bytes();
        let (verdict, _, got) = Parsers::new().parse_with(lang, bytes, Limits::DEFAULT, |t| {
            symbols::collect(lang, t, bytes, walk_cap(bytes.len()), usize::MAX)
        });
        if verdict != Verdict::Clean {
            return None;
        }
        got.flatten().map(|(s, _)| s)
    }

    /// `(old_start, old_len, new_start, new_len)` of each hunk, numbered in order.
    fn ranges(hunks: &[(u32, u32, u32, u32)]) -> Vec<HunkRange> {
        hunks
            .iter()
            .enumerate()
            .map(|(i, &(os, ol, ns, nl))| HunkRange {
                index: u32::try_from(i).unwrap(),
                old_start: os,
                old_len: ol,
                new_start: ns,
                new_len: nl,
            })
            .collect()
    }

    fn name<'a>(src: &'a str, d: &Def) -> &'a str {
        src.get(d.name.start as usize..d.name.end as usize)
            .expect("a name in range")
    }

    /// One line for each changed definition: side, kind, name, state and the
    /// hunks with their `via`.
    fn render(
        got: &Changes,
        old: Option<&Symbols>,
        new: Option<&Symbols>,
        old_src: &str,
        new_src: &str,
    ) -> Vec<String> {
        got.changed
            .iter()
            .map(|c| {
                let (s, text, side) = match c.side {
                    Side::Added => (new, new_src, "new"),
                    Side::Removed => (old, old_src, "old"),
                };
                let d = s
                    .and_then(|s| s.defs.get(c.def as usize))
                    .expect("a def of that side");
                let hunks: Vec<String> =
                    c.hunks.iter().map(|(h, v)| format!("{h}:{v:?}")).collect();
                format!(
                    "{side} {:?} {} {:?} {}",
                    d.kind,
                    name(text, d),
                    c.state,
                    hunks.join(",")
                )
            })
            .collect()
    }

    /// The changed definitions of `old` to `new` with the hunks given.
    fn table(lang: Language, old: &str, new: &str, hunks: &[(u32, u32, u32, u32)]) -> Vec<String> {
        let (o, n) = (parse(lang, old), parse(lang, new));
        let got = changed_symbols(
            lang,
            o.as_ref(),
            n.as_ref(),
            old.as_bytes(),
            new.as_bytes(),
            &ranges(hunks),
        );
        assert!(!got.cut);
        render(&got, o.as_ref(), n.as_ref(), old, new)
    }

    /// The hunks of the line diff, as `table` takes them.
    fn diff(old: &str, new: &str) -> Vec<(u32, u32, u32, u32)> {
        let to = |x: usize| u32::try_from(x).unwrap();
        diff_lines(old.as_bytes(), new.as_bytes())
            .iter()
            .map(|h| {
                (
                    to(h.old_start),
                    to(h.old_len),
                    to(h.new_start),
                    to(h.new_len),
                )
            })
            .collect()
    }

    /// `table` with the hunks of the line diff.
    fn diffed(lang: Language, old: &str, new: &str) -> Vec<String> {
        table(lang, old, new, &diff(old, new))
    }

    const BODY_OLD: &str = "fn alpha() {\n    one();\n}\nfn beta() {\n    two();\n}\n";
    const BODY_NEW: &str = "fn alpha() {\n    uno();\n}\nfn beta() {\n    two();\n}\n";

    /// A body edit changes the function it is in and nothing else.
    #[test]
    fn changed_table_body_edit() {
        assert_eq!(
            table(RS, BODY_OLD, BODY_NEW, &[(1, 1, 1, 1)]),
            ["new Function alpha Modified 0:Overlap"]
        );
        // The same, through the line diff.
        assert_eq!(
            diffed(RS, BODY_OLD, BODY_NEW),
            ["new Function alpha Modified 0:Overlap"]
        );
    }

    /// Of the definitions a hunk overlaps, the innermost wins: an enclosing
    /// function whose header and first line the hunk does not touch is not
    /// changed (R3 of the spike).
    #[test]
    fn the_innermost_definition_wins() {
        let old = "fn outer() {\n    let a = 1;\n    fn inner() {\n        body();\n    }\n    let b = 2;\n}\n";
        let new = old.replace("body()", "other()");
        assert_eq!(
            table(RS, old, &new, &[(3, 1, 3, 1)]),
            ["new Function inner Modified 0:Overlap"]
        );
        // A hunk in the enclosing function's own body, beside the inner one.
        let new = old.replace("let a = 1", "let a = 2");
        assert_eq!(
            table(RS, old, &new, &[(1, 1, 1, 1)]),
            ["new Function outer Modified 0:Overlap"]
        );
    }

    /// A hunk that starts in the body of an enclosing definition and covers a
    /// nested one whole changes the nested one only: the enclosing definition's
    /// header and first line are not touched and it is not covered.
    #[test]
    fn an_enclosing_definition_the_hunk_enters_is_not_changed() {
        let old = "fn outer() {\n    let a = 1;\n    let b = 2;\n    fn inner() {\n        x();\n    }\n    let c = 3;\n}\n";
        let new = old.replace("let b = 2", "let b = 3").replace("x()", "y()");
        assert_eq!(
            table(RS, old, &new, &[(2, 4, 2, 4)]),
            ["new Function inner Modified 0:Overlap"]
        );
    }

    /// A hunk that covers a whole nested module changes the module and the
    /// function in it.
    #[test]
    fn a_hunk_over_a_whole_module_changes_both() {
        let old = "mod m {\n    fn f() {\n        x();\n    }\n}\nfn tail() {}\n";
        let new = old.replace("x()", "y()");
        assert_eq!(
            table(RS, old, &new, &[(0, 5, 0, 5)]),
            [
                "new Module m Modified 0:Overlap",
                "new Function f Modified 0:Overlap"
            ]
        );
    }

    /// A hunk that touches the first line of an enclosing definition and also
    /// one inside it changes both; the enclosing one is tied by the header rule.
    /// A signature edit of a function with no inner definition is an overlap.
    #[test]
    fn a_header_touch_of_an_enclosing_definition_is_header() {
        let old = "mod m {\n    fn f() {\n        x();\n    }\n}\n";
        let new = old
            .replace("mod m", "pub mod m")
            .replace("fn f()", "pub fn f()");
        assert_eq!(
            table(RS, old, &new, &[(0, 2, 0, 2)]),
            [
                "new Module m Modified 0:Header",
                "new Function f Modified 0:Overlap"
            ]
        );
        // A line of a multi-line signature.
        let old = "fn a(\n    x: u8,\n) -> u8 {\n    x\n}\n";
        let new = old.replace("x: u8", "x: u16");
        assert_eq!(
            table(RS, old, &new, &[(1, 1, 1, 1)]),
            ["new Function a Modified 0:Overlap"]
        );
    }

    /// A hunk that starts inside the multi-line header of a definition and runs
    /// into a definition in its body ties the outer one by the header rule, and
    /// the inner one by overlap.
    #[test]
    fn a_hunk_from_a_header_into_the_body_ties_the_outer_definition_by_header() {
        let old = "fn a(\n    x: u8,\n) -> u8 {\n    fn inner() {}\n    x\n}\n";
        let new = old
            .replace("x: u8", "x: u16")
            .replace("inner() {}", "inner() { 1; }");
        assert_eq!(
            table(RS, old, &new, &[(1, 3, 1, 3)]),
            [
                "new Function a Modified 0:Header",
                "new Function inner Modified 0:Overlap"
            ]
        );
        // The same from a hunk that starts below the header: only the inner one.
        assert_eq!(
            table(RS, old, &new, &[(3, 1, 3, 1)]),
            ["new Function inner Modified 0:Overlap"]
        );
    }

    /// A hunk in a method does not link its class, and three methods are three
    /// symbols (R3, U4).
    #[test]
    fn a_hunk_in_a_method_does_not_change_its_class() {
        let old = "class K:\n    def one(self):\n        return 1\n    def two(self):\n        return 2\n    def three(self):\n        return 3\n";
        let new = old
            .replace("return 1", "return 10")
            .replace("return 2", "return 20")
            .replace("return 3", "return 30");
        assert_eq!(
            table(PY, old, &new, &[(2, 1, 2, 1)]),
            ["new Function one Modified 0:Overlap"]
        );
        assert_eq!(
            table(PY, old, &new, &[(2, 1, 2, 1), (4, 1, 4, 1), (6, 1, 6, 1)]),
            [
                "new Function one Modified 0:Overlap",
                "new Function two Modified 1:Overlap",
                "new Function three Modified 2:Overlap"
            ]
        );
    }

    /// A comment, an attribute or a decorator directly before a definition
    /// belongs to it, by the decoration rule.
    #[test]
    fn decoration_attaches_to_the_next_definition() {
        let old = "fn a() {}\n\n/// Doc.\n#[inline]\nfn b() {}\n";
        let doc = old.replace("Doc.", "Docs.");
        assert_eq!(
            table(RS, old, &doc, &[(2, 1, 2, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        let attr = old.replace("inline", "inline(never)");
        assert_eq!(
            table(RS, old, &attr, &[(3, 1, 3, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        // Through the line diff.
        assert_eq!(
            diffed(RS, old, &doc),
            ["new Function b Modified 0:Decoration"]
        );
        let old = "def a(): pass\n@deco\ndef b(): pass\n";
        let new = old.replace("@deco", "@deco2");
        assert_eq!(
            table(PY, old, &new, &[(1, 1, 1, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        // A block comment and a comment of the other kind.
        let old = "fn a() {}\n/* note */\nfn b() {}\n";
        let new = old.replace("note", "memo");
        assert_eq!(
            table(RS, old, &new, &[(1, 1, 1, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
    }

    /// A run of blank lines between the decoration and the definition does not
    /// break the attachment, and neither does a hunk of blank lines alone.
    #[test]
    fn a_blank_run_between_decoration_and_definition_attaches() {
        let old = "fn a() {}\n// note\n\n\n\nfn b() {}\n";
        let new = old.replace("note", "memo");
        assert_eq!(
            table(RS, old, &new, &[(1, 1, 1, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        let new = "fn a() {}\n// note\n\nfn b() {}\n";
        assert_eq!(
            table(RS, old, new, &[(2, 2, 2, 0)]),
            ["new Function b Modified 0:Decoration"]
        );
    }

    /// The decoration rule needs only decoration and blank lines to the next
    /// definition, and the hunk itself must be decoration. A comment before
    /// nothing, a comment before code, and an import that is changed right
    /// before a function link no definition.
    #[test]
    fn decoration_stops_at_code() {
        // A comment before nothing.
        let old = "fn a() {}\n// tail\n";
        let new = old.replace("tail", "end");
        assert_eq!(table(RS, old, &new, &[(1, 1, 1, 1)]), Vec::<String>::new());
        // An import between the comment and the function.
        let old = "// note\nuse std::fmt;\nfn b() {}\n";
        let new = old.replace("note", "memo");
        assert_eq!(table(RS, old, &new, &[(0, 1, 0, 1)]), Vec::<String>::new());
        // The hunk is the import: not decoration.
        let new = old.replace("fmt", "io");
        assert_eq!(table(RS, old, &new, &[(1, 1, 1, 1)]), Vec::<String>::new());
        // An import added right before a function, so the hunk has no old lines.
        let old = "fn b() {}\n";
        let new = "use std::io;\nfn b() {}\n";
        assert_eq!(table(RS, old, new, &[(0, 0, 0, 1)]), Vec::<String>::new());
    }

    /// A pure deletion changes the definition that strictly contains the
    /// insertion point: not one that starts at it, and not one that ended before.
    #[test]
    fn a_pure_deletion_is_contained_strictly() {
        let old = "fn a() {\n    one();\n    two();\n}\n";
        let new = "fn a() {\n    two();\n}\n";
        assert_eq!(
            table(RS, old, new, &[(1, 1, 1, 0)]),
            ["new Function a Modified 0:Overlap"]
        );
        // The line before a function is deleted: the insertion point is the
        // function's first row, which is not inside it.
        let old = "use x;\nfn a() {\n}\n";
        let new = "fn a() {\n}\n";
        assert_eq!(table(RS, old, new, &[(0, 1, 0, 0)]), Vec::<String>::new());
        // The line after a function: the insertion point is one past its last row.
        let old = "fn a() {\n}\nuse y;\nfn b() {}\n";
        let new = "fn a() {\n}\nfn b() {}\n";
        assert_eq!(table(RS, old, new, &[(2, 1, 2, 0)]), Vec::<String>::new());
        // The last line of a function's body: inside it.
        let old = "fn a() {\n    x();\n    y();\n}\n";
        let new = "fn a() {\n    x();\n}\n";
        assert_eq!(
            table(RS, old, new, &[(2, 1, 2, 0)]),
            ["new Function a Modified 0:Overlap"]
        );
        // A deleted comment directly before a function is decoration of it.
        let old = "// gone\nfn a() {\n}\n";
        let new = "fn a() {\n}\n";
        assert_eq!(
            table(RS, old, new, &[(0, 1, 0, 0)]),
            ["new Function a Modified 0:Decoration"]
        );
    }

    /// A function that is gone is a removed symbol, on the old side; a rename is
    /// a removal and an addition; a new function is added.
    #[test]
    fn removed_renamed_and_added_functions() {
        let old = "fn keep() {}\nfn gone() {\n    x();\n}\n";
        let new = "fn keep() {}\n";
        assert_eq!(
            table(RS, old, new, &[(1, 3, 1, 0)]),
            ["old Function gone Removed 0:Overlap"]
        );
        let old = "fn old_name() {\n    x();\n}\n";
        let new = "fn new_name() {\n    x();\n}\n";
        assert_eq!(
            table(RS, old, new, &[(0, 1, 0, 1)]),
            [
                "new Function new_name Added 0:Overlap",
                "old Function old_name Removed 0:Overlap"
            ]
        );
        let old = "fn a() {}\n";
        let new = "fn a() {}\nfn b() {}\n";
        assert_eq!(
            table(RS, old, new, &[(1, 0, 1, 1)]),
            ["new Function b Added 0:Overlap"]
        );
        // A function edited and one removed: the old-side definition that is
        // still present at the head is not removed.
        let old = "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n";
        let new = "fn a() {\n    z();\n}\n";
        assert_eq!(
            table(RS, old, new, &[(1, 1, 1, 1), (3, 3, 3, 0)]),
            [
                "new Function a Modified 0:Overlap",
                "old Function b Removed 1:Overlap"
            ]
        );
    }

    /// Two definitions of one name are two symbols; a removal needs the name
    /// absent from the whole new side.
    #[test]
    fn two_same_named_functions_are_two_symbols() {
        let old = "impl A {\n    fn new() {\n        1;\n    }\n}\nimpl B {\n    fn new() {\n        2;\n    }\n}\n";
        let new = old.replace("1;", "10;").replace("2;", "20;");
        let got = table(RS, old, &new, &[(2, 1, 2, 1), (7, 1, 7, 1)]);
        assert_eq!(
            got,
            [
                "new Function new Modified 0:Overlap",
                "new Function new Modified 1:Overlap"
            ]
        );
        let (o, n) = (parse(RS, old).unwrap(), parse(RS, &new).unwrap());
        let r = changed_symbols(
            RS,
            Some(&o),
            Some(&n),
            old.as_bytes(),
            new.as_bytes(),
            &ranges(&[(2, 1, 2, 1), (7, 1, 7, 1)]),
        );
        let defs: Vec<u32> = r.changed.iter().map(|c| c.def).collect();
        assert_eq!(defs, [0, 1], "two definitions, two entries");
        // One of the two is deleted: the name is still on the new side.
        let new = "impl A {\n    fn new() {\n        1;\n    }\n}\n";
        assert_eq!(table(RS, old, new, &[(5, 5, 5, 0)]), Vec::<String>::new());
    }

    /// A symbol is the pair (kind, name): a function replaced by a type of the
    /// same name is a removal and an addition.
    #[test]
    fn kind_and_name_decide_the_state() {
        let old = "fn thing() {}\n";
        let new = "struct thing;\n";
        assert_eq!(
            table(RS, old, new, &[(0, 1, 0, 1)]),
            [
                "new Struct thing Added 0:Overlap",
                "old Function thing Removed 0:Overlap"
            ]
        );
    }

    /// A side that is not clean gives no symbols and no claim: a new side that
    /// did not parse gives nothing, not even a removal; an unclean old side makes
    /// every symbol `Modified`; an added file's symbols are `Added` and a deleted
    /// file's are `Removed`.
    #[test]
    fn a_side_that_did_not_parse_makes_no_claim() {
        let old = "fn a() {\n    x();\n}\n";
        let broken = "fn a( {\n    x();\n}\n";
        assert_eq!(parse(RS, broken), None);
        assert_eq!(
            table(RS, old, broken, &[(0, 1, 0, 1)]),
            Vec::<String>::new()
        );
        let new = "fn a() {\n    y();\n}\n";
        assert_eq!(
            table(RS, broken, new, &[(1, 1, 1, 1)]),
            ["new Function a Modified 0:Overlap"]
        );
        assert_eq!(
            table(RS, "", new, &[(0, 0, 0, 3)]),
            ["new Function a Added 0:Overlap"]
        );
        assert_eq!(
            table(RS, old, "", &[(0, 3, 0, 0)]),
            ["old Function a Removed 0:Overlap"]
        );
        // A side that is missing, not just empty: the file was added or deleted.
        let (o, n) = (parse(RS, old).unwrap(), parse(RS, new).unwrap());
        let gone = changed_symbols(
            RS,
            Some(&o),
            None,
            old.as_bytes(),
            b"",
            &ranges(&[(0, 3, 0, 0)]),
        );
        assert_eq!(
            render(&gone, Some(&o), None, old, ""),
            ["old Function a Removed 0:Overlap"]
        );
        let born = changed_symbols(
            RS,
            None,
            Some(&n),
            b"",
            new.as_bytes(),
            &ranges(&[(0, 0, 0, 3)]),
        );
        assert_eq!(
            render(&born, None, Some(&n), "", new),
            ["new Function a Added 0:Overlap"]
        );
    }

    /// CRLF does not move a row or hide a decoration.
    #[test]
    fn crlf_files_give_the_same_answers() {
        let old = "fn a() {}\r\n\r\n/// Doc.\r\nfn b() {\r\n    x();\r\n}\r\n";
        let doc = old.replace("Doc.", "Docs.");
        assert_eq!(
            table(RS, old, &doc, &[(2, 1, 2, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        let body = old.replace("x()", "y()");
        assert_eq!(
            table(RS, old, &body, &[(4, 1, 4, 1)]),
            ["new Function b Modified 0:Overlap"]
        );
    }

    /// Ranges that are zero, past the end of the file, out of order, overlapping
    /// or at the top of the `u32` range give no panic and no link past the file.
    #[test]
    fn odd_ranges_never_panic() {
        let (o, n) = (parse(RS, BODY_OLD), parse(RS, BODY_NEW));
        let weird: &[(u32, u32, u32, u32)] = &[
            (0, 0, 0, 0),
            (u32::MAX, u32::MAX, u32::MAX, u32::MAX),
            (u32::MAX, 0, u32::MAX, 0),
            (7, 100, 7, 100),
            (1, 1, 1, 1),
            (1, 1, 1, 1),
            (0, u32::MAX, 0, u32::MAX),
            (5, 0, 5, 0),
        ];
        for h in weird {
            let got = changed_symbols(
                RS,
                o.as_ref(),
                n.as_ref(),
                BODY_OLD.as_bytes(),
                BODY_NEW.as_bytes(),
                &ranges(&[*h]),
            );
            for c in &got.changed {
                let defs = match c.side {
                    Side::Added => &n.as_ref().unwrap().defs,
                    Side::Removed => &o.as_ref().unwrap().defs,
                };
                assert!(defs.get(c.def as usize).is_some(), "{h:?}");
            }
        }
        // All together, in an order that is not sorted.
        let all = changed_symbols(
            RS,
            o.as_ref(),
            n.as_ref(),
            BODY_OLD.as_bytes(),
            BODY_NEW.as_bytes(),
            &ranges(weird),
        );
        assert!(!all.cut);
        // Nothing past the file: a hunk after the last row links nothing.
        assert_eq!(
            table(RS, BODY_OLD, BODY_NEW, &[(50, 3, 50, 3)]),
            Vec::<String>::new()
        );
        // No symbols and no source at all.
        let none = changed_symbols(RS, None, None, b"", b"", &ranges(weird));
        assert_eq!(none, Changes::default());
    }

    /// A skipped name (over 256 bytes) cannot be a symbol, so a change to it is
    /// not in the result, and the result says that something was skipped.
    #[test]
    fn a_skipped_name_is_reported() {
        let long = format!("fn {}() {{\n    x();\n}}\n", "n".repeat(300));
        let (o, n) = (
            parse(RS, &long).unwrap(),
            parse(RS, &long.replace("x()", "y()")).unwrap(),
        );
        assert!(o.names_skipped && n.names_skipped);
        let got = changed_symbols(
            RS,
            Some(&o),
            Some(&n),
            long.as_bytes(),
            long.replace("x()", "y()").as_bytes(),
            &ranges(&[(1, 1, 1, 1)]),
        );
        assert_eq!(got.changed, []);
        assert!(got.names_skipped);
        // One side is enough.
        let short = "fn a() {\n    x();\n}\n";
        let got = changed_symbols(
            RS,
            Some(&o),
            parse(RS, short).as_ref(),
            long.as_bytes(),
            short.as_bytes(),
            &ranges(&[(0, 4, 0, 3)]),
        );
        assert!(got.names_skipped);
        // The same file with a short name has none.
        let ok = "fn a() {\n    x();\n}\n";
        let (o, n) = (
            parse(RS, ok).unwrap(),
            parse(RS, &ok.replace("x()", "y()")).unwrap(),
        );
        let got = changed_symbols(
            RS,
            Some(&o),
            Some(&n),
            ok.as_bytes(),
            ok.replace("x()", "y()").as_bytes(),
            &ranges(&[(1, 1, 1, 1)]),
        );
        assert_eq!(got.changed.len(), 1);
        assert!(!got.names_skipped);
    }

    /// The text rule for decoration follows the grammar closely enough that code
    /// which only looks like a comment or an attribute is not decoration: a
    /// dereference, a product or a matrix product that starts a line. Real
    /// comments, attributes and decorators still are.
    #[test]
    fn text_that_only_looks_like_decoration_is_not() {
        for (line, edited) in [("*p += 1;", "*p += 2;"), ("* y;", "* z;")] {
            let old = format!("fn a() {{}}\n{line}\nfn b() {{}}\n");
            let new = old.replace(line, edited);
            assert!(parse(RS, &old).is_some(), "{old}");
            assert_eq!(
                table(RS, &old, &new, &[(1, 1, 1, 1)]),
                Vec::<String>::new(),
                "{line}"
            );
        }
        let old = "x = (a\n    @ b)\ndef f(): pass\n";
        let new = old.replace("@ b", "@ c");
        assert!(parse(PY, old).is_some());
        assert_eq!(table(PY, old, &new, &[(1, 1, 1, 1)]), Vec::<String>::new());
        // Still decoration.
        let old = "def a(): pass\n@decorator\ndef b(): pass\n";
        let new = old.replace("@decorator", "@decorator2");
        assert_eq!(
            table(PY, old, &new, &[(1, 1, 1, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        let old = "def a(): pass\n@_d\ndef b(): pass\n";
        let new = old.replace("@_d", "@_e");
        assert_eq!(
            table(PY, old, &new, &[(1, 1, 1, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        let old = "fn a() {}\n// c\nfn b() {}\n";
        let new = old.replace("// c", "// d");
        assert_eq!(
            table(RS, old, &new, &[(1, 1, 1, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        // The last line of a block comment.
        let old = "fn a() {}\n/* c\n*/\nfn b() {}\n";
        let new = old.replace("*/\n", "*/ \n");
        assert_eq!(
            table(RS, old, &new, &[(2, 1, 2, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
    }

    /// The room a caller gives bounds the links of the file, and running out of
    /// it is reported as a cut.
    #[test]
    fn the_room_given_bounds_the_links() {
        let depth = 1_000u32;
        let rows = 2 * depth;
        let defs: Vec<Def> = (0..depth)
            .map(|i| Def {
                kind: SymKind::Const,
                name: 0..1,
                start_byte: i,
                end_byte: rows - i,
                first_row: i,
                last_row: rows - 1 - i,
                header_rows: rows - 2 * i,
            })
            .collect();
        let syms = Symbols {
            defs,
            idents: Vec::new(),
            names_skipped: false,
            test_ranges: Vec::new(),
            test_ranges_cut: false,
        };
        let hunk = ranges(&[(depth, 1, depth, 1)]);
        let run =
            |room| super::changed_symbols(RS, Some(&syms), Some(&syms), b"x", b"x", &hunk, room);
        let links = |c: &Changes| c.changed.iter().map(|c| c.hunks.len()).sum::<usize>();
        let all = run(usize::MAX);
        assert_eq!(
            (links(&all), all.cut),
            (usize::try_from(depth).unwrap(), false)
        );
        let some = run(300);
        assert_eq!((links(&some), some.cut), (300, true));
        let none = run(0);
        assert_eq!((links(&none), none.cut), (0, true));
        // Enough room to the exact link is not a cut.
        let exact = run(usize::try_from(depth).unwrap());
        assert!(!exact.cut);
    }

    /// Runs the closure on a worker with a time limit.
    fn within<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        // Measured on a debug build, Apple M-series: 0.2 to 0.6 s for each case.
        // The M1.4 hostile test takes 2.7 s there. The limit is 5 s: 5,000
        // hunks against 100,000 definitions in a nested loop is 500 million
        // steps and takes 9 s, and a busy machine is not 8 times slower.
        review_testkit::with_timeout(Duration::from_secs(5), what, f)
    }

    /// `n` one-line functions `fn f{i}() {}`, as symbols and source, built
    /// directly: a parse of 100,000 of them is not what this test is about.
    fn flat(n: usize) -> (Symbols, String) {
        let mut src = String::new();
        let mut defs = Vec::with_capacity(n);
        for i in 0..n {
            let at = src.len();
            let line = format!("fn f{i}() {{}}\n");
            let name_start = at + 3;
            let name_end = name_start + line.len() - 3 - "() {}\n".len();
            src.push_str(&line);
            defs.push(Def {
                kind: SymKind::Function,
                name: u32::try_from(name_start).unwrap()..u32::try_from(name_end).unwrap(),
                start_byte: u32::try_from(at).unwrap(),
                end_byte: u32::try_from(at + line.len() - 1).unwrap(),
                first_row: u32::try_from(i).unwrap(),
                last_row: u32::try_from(i).unwrap(),
                header_rows: 1,
            });
        }
        let s = Symbols {
            defs,
            idents: Vec::new(),
            names_skipped: false,
            test_ranges: Vec::new(),
            test_ranges_cut: false,
        };
        (s, src)
    }

    /// 5,000 hunks against 100,000 definitions, and one hunk over all of them,
    /// stay linear in the sum.
    #[test]
    fn five_thousand_hunks_against_a_hundred_thousand_definitions() {
        within("5,000 hunks, 100,000 defs", || {
            let n = 100_000;
            let (syms, src) = flat(n);
            let hunks: Vec<HunkRange> = (0..5_000u32)
                .map(|i| HunkRange {
                    index: i,
                    old_start: i * 20,
                    old_len: 1,
                    new_start: i * 20,
                    new_len: 1,
                })
                .collect();
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &hunks,
            );
            assert!(!got.cut);
            assert_eq!(got.changed.len(), 5_000);
            assert!(got.changed.iter().enumerate().all(|(k, c)| {
                c.def == u32::try_from(k * 20).unwrap()
                    && c.state == SymState::Modified
                    && c.hunks == [(u32::try_from(k).unwrap(), Via::Overlap)]
            }));
            // One hunk over the whole file: every definition, once.
            let all = [HunkRange {
                index: 0,
                old_start: 0,
                old_len: u32::try_from(n).unwrap(),
                new_start: 0,
                new_len: u32::try_from(n).unwrap(),
            }];
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &all,
            );
            assert_eq!(got.changed.len(), n);
            assert!(got.changed.iter().all(|c| c.hunks.len() == 1));
            // The same hunk against a new side that has none of the old names:
            // 100,000 removed and 100,000 added.
            let (other, other_src) = {
                let (s, text) = flat(n);
                (s, text.replace("fn f", "fn g"))
            };
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&other),
                src.as_bytes(),
                other_src.as_bytes(),
                &all,
            );
            assert_eq!(got.changed.len(), 2 * n);
        });
    }

    /// 30,000 nested modules, then 5,000 hunks on the closing braces: each hunk
    /// changes the innermost module still open, and nothing climbs the stack.
    #[test]
    fn a_deep_nest_is_linear() {
        within("30,000 nested modules", || {
            let depth = 30_000usize;
            let src = format!(
                "{}fn f() {{}}\n{}",
                "mod a {\n".repeat(depth),
                "}\n".repeat(depth)
            );
            let syms = parse(RS, &src).expect("a clean parse");
            assert_eq!(syms.defs.len(), depth + 1);
            let hunks: Vec<HunkRange> = (0..5_000u32)
                .map(|k| {
                    let row = u32::try_from(depth).unwrap() + 1 + k;
                    HunkRange {
                        index: k,
                        old_start: row,
                        old_len: 1,
                        new_start: row,
                        new_len: 1,
                    }
                })
                .collect();
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &hunks,
            );
            assert_eq!(got.changed.len(), 5_000);
            // Hunk `k` is on the closing brace of module `depth - 1 - k`.
            for c in &got.changed {
                let (h, via) = c.hunks[0];
                assert_eq!(via, Via::Overlap);
                assert_eq!(c.def as usize, depth - 1 - h as usize);
            }
            // One hunk on the line of `f` in the middle: `f` alone.
            let one = [HunkRange {
                index: 0,
                old_start: u32::try_from(depth).unwrap(),
                old_len: 1,
                new_start: u32::try_from(depth).unwrap(),
                new_len: 1,
            }];
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &one,
            );
            assert_eq!(got.changed.len(), 1);
            assert_eq!(got.changed[0].def as usize, depth);
        });
    }

    /// Definitions with no body, nested 30,000 deep, have a header that is all
    /// of their lines: a hunk deep inside ties every one of them. The links are
    /// capped, the cap is reported, and the work stays bounded.
    #[test]
    fn the_link_cap_bounds_a_deep_header_chain() {
        within("deep header chain", || {
            let depth = 30_000u32;
            let rows = 2 * depth;
            let defs: Vec<Def> = (0..depth)
                .map(|i| Def {
                    kind: SymKind::Const,
                    name: 0..1,
                    start_byte: i,
                    end_byte: rows - i,
                    first_row: i,
                    last_row: rows - 1 - i,
                    header_rows: rows - 2 * i,
                })
                .collect();
            let syms = Symbols {
                defs,
                idents: Vec::new(),
                names_skipped: false,
                test_ranges: Vec::new(),
                test_ranges_cut: false,
            };
            let hunks: Vec<HunkRange> = (0..5_000u32)
                .map(|k| HunkRange {
                    index: k,
                    old_start: depth - 2_500 + k,
                    old_len: 1,
                    new_start: depth - 2_500 + k,
                    new_len: 1,
                })
                .collect();
            let got = changed_symbols(RS, Some(&syms), Some(&syms), b"x", b"x", &hunks);
            assert!(got.cut, "1.4e8 links were asked for");
            let links: usize = got.changed.iter().map(|c| c.hunks.len()).sum();
            assert!(links <= 1_000_000, "{links} links");
            assert!(links > 0);
        });
    }

    /// 5,000 hunks inside a run of 100,000 blank lines before a function: each
    /// is decoration of that function, and the run is scanned once.
    #[test]
    fn a_hundred_thousand_blank_lines_are_scanned_once() {
        within("100,000 blank lines", || {
            let src = format!("{}fn f() {{}}\n", "\n".repeat(100_000));
            let syms = parse(RS, &src).expect("a clean parse");
            let hunks: Vec<HunkRange> = (0..5_000u32)
                .map(|k| HunkRange {
                    index: k,
                    old_start: k * 20,
                    old_len: 1,
                    new_start: k * 20,
                    new_len: 1,
                })
                .collect();
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &hunks,
            );
            assert_eq!(got.changed.len(), 1);
            let c = &got.changed[0];
            assert_eq!(c.hunks.len(), 5_000);
            assert!(c.hunks.iter().all(|&(_, v)| v == Via::Decoration));
            // The same with every row a comment line and a function after each.
            let src: String = (0..20_000)
                .map(|i| format!("// c{i}\nfn f{i}() {{}}\n"))
                .collect();
            let syms = parse(RS, &src).expect("a clean parse");
            let hunks: Vec<HunkRange> = (0..20_000u32)
                .map(|k| HunkRange {
                    index: k,
                    old_start: 2 * k,
                    old_len: 1,
                    new_start: 2 * k,
                    new_len: 1,
                })
                .collect();
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &hunks,
            );
            assert_eq!(got.changed.len(), 20_000);
            assert!(got.changed.iter().all(|c| c.hunks.len() == 1));
        });
    }
}
