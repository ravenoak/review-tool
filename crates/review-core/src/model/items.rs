//! Items and item-level `moved_from` (ADR 0024, R71).
//!
//! An *item* is a maximal run of root children of a clean parse that is zero or
//! more decorations followed by one definition (the M1.4 `Class`), on whole
//! lines and at least 2 lines long. It is *removed* if all its lines lie in the
//! old range of one hunk and *added* if they lie in the new range of one hunk. A
//! removed item pairs with an added one when their key (language, SHA-256 of the
//! bytes with ASCII whitespace trimmed at both ends) occurs exactly once among
//! all removed items of the model and exactly once among all added ones. One
//! edge joins the two hunks of a pair, with the item pairs as evidence.
//!
//! `items` looks a hunk's range up by binary search and reads only the children
//! inside it, so one side costs `O(log n)` for each hunk plus the children and
//! bytes the hunks hold. The two scans that check whole lines stop at the first
//! byte that is not white space, and no two items share a line, so they read each
//! byte at most twice over a side. No walk recurses (R60).

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use super::ModelHunk;
use super::facts::{Class, SideFacts};
use super::graph::{Edge, EdgeKind, Provenance, Span, SpanSide};
use super::language::Language;
use super::moves::Side;
use super::whitespace::byte_range;

/// The most items the engine keeps for one model, in file order (R71). Past it
/// the model says `move_items` in `graph.incomplete`.
pub(crate) const MAX_MOVE_ITEMS: usize = 100_000;

/// The most item pairs one edge lists as evidence (R69).
pub(crate) const MAX_EVIDENCE_ITEMS: usize = 32;

/// A removed or an added item, as the pairing needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Item {
    /// `Removed`: the old side. `Added`: the new side.
    pub side: Side,
    pub lang: Language,
    /// SHA-256 over the item's bytes, trimmed.
    pub key: [u8; 32],
    /// The hunk that holds every line of the item.
    pub hunk: u32,
    /// The 0-based line of the item's first line, on its side.
    pub first_line: u32,
    /// The number of lines, at least 2.
    pub lines: u32,
    /// The index into `files`.
    pub file: u32,
}

/// A removed item and the added item it pairs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ItemPair {
    pub removed: Item,
    pub added: Item,
}

/// ASCII white space as R71 means it.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// The bytes an item's key hashes, read back from its lines: lines
/// `first..first + count` of `src`, with ASCII white space trimmed at both ends.
/// An item covers whole lines (R71), so this is the item's own bytes. The range
/// is clamped to `src`, so no input panics. The verifier uses it for
/// `graph_move_bytes`, so the engine and the verifier trim alike.
pub(crate) fn trimmed_lines<'a>(
    src: &'a [u8],
    starts: &[u32],
    first: usize,
    count: usize,
) -> &'a [u8] {
    let bytes = src
        .get(byte_range(starts, src.len(), first, count))
        .unwrap_or_default();
    let from = bytes
        .iter()
        .position(|&b| !is_space(b))
        .unwrap_or(bytes.len());
    let to = bytes
        .iter()
        .rposition(|&b| !is_space(b))
        .map_or(from, |i| i + 1);
    &bytes[from..to]
}

/// The 0-based line that holds the byte at `pos`.
fn line_of(starts: &[u32], pos: usize) -> usize {
    starts
        .partition_point(|&s| s as usize <= pos)
        .saturating_sub(1)
}

/// The items of one side (R71). `ranges` is `(hunk, first line, line count)` of
/// each hunk that has lines on this side, sorted by first line. `file` and the
/// hunk numbers are copied into the items as given.
pub(crate) fn items(
    lang: Language,
    side: Side,
    facts: &SideFacts,
    src: &[u8],
    starts: &[u32],
    file: u32,
    ranges: &[(u32, u32, u32)],
) -> Vec<Item> {
    let children = &facts.children;
    let mut out = Vec::new();
    for &(hunk, first, count) in ranges {
        let (Ok(first_us), Ok(count_us)) = (usize::try_from(first), usize::try_from(count)) else {
            continue;
        };
        let range = byte_range(starts, src.len(), first_us, count_us);
        let inside = |i: usize| {
            children
                .get(i)
                .is_some_and(|c| (c.start as usize) < range.end)
        };
        let mut i = children.partition_point(|c| (c.start as usize) < range.start);
        // A run that began before the hunk cannot lie inside it: skip to its end.
        if i > 0
            && children
                .get(i - 1)
                .is_some_and(|c| c.class == Class::Decoration)
        {
            while inside(i) && children[i].class == Class::Decoration {
                i += 1;
            }
            i += 1;
        }
        while inside(i) {
            // `i` starts a run: decorations, then the child that ends it.
            let mut j = i;
            while inside(j) && children[j].class == Class::Decoration {
                j += 1;
            }
            let (Some(head), Some(tail)) = (children.get(i), children.get(j)) else {
                break;
            };
            if !inside(j) {
                break;
            }
            i = j + 1;
            if tail.class != Class::Definition {
                continue;
            }
            let start = head.start as usize;
            let Some(text) = src.get(tail.start as usize..tail.end as usize) else {
                continue;
            };
            let Some(last) = text.iter().rposition(|&b| !is_space(b)) else {
                continue;
            };
            let end = tail.start as usize + last + 1;
            let (first_line, last_line) = (line_of(starts, start), line_of(starts, end - 1));
            // At least 2 lines, ending inside the hunk. The item starts inside
            // it: the search above only visits children that start in the range.
            if last_line <= first_line || last_line >= first_us.saturating_add(count_us) {
                continue;
            }
            // Whole lines: only white space before it on its first line and
            // after it on its last.
            let before = src.get(..start).unwrap_or_default();
            let after = src.get(end..).unwrap_or_default();
            if !before
                .iter()
                .rev()
                .take_while(|&&b| b != b'\n')
                .all(|&b| is_space(b))
                || !after
                    .iter()
                    .take_while(|&&b| b != b'\n')
                    .all(|&b| is_space(b))
            {
                continue;
            }
            let (Ok(first_line), Ok(lines), Some(bytes)) = (
                u32::try_from(first_line),
                u32::try_from(last_line - first_line + 1),
                src.get(start..end),
            ) else {
                continue;
            };
            out.push(Item {
                side,
                lang,
                key: Sha256::digest(bytes).into(),
                hunk,
                first_line,
                lines,
                file,
            });
        }
    }
    out
}

/// How many items of a key are on each side, and the first index of each.
#[derive(Default)]
struct Slot {
    removed: (u32, usize),
    added: (u32, usize),
}

/// The pairs of removed and added items whose (language, key) is exactly once
/// among the removed items and exactly once among the added ones, whatever the
/// hunk or file (R71). Sorted by (removed file, removed first line). The work is
/// `O(n log n)` in the number of items.
pub(crate) fn pair_items(items: &[Item]) -> Vec<ItemPair> {
    let mut slots: BTreeMap<(Language, [u8; 32]), Slot> = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        let slot = slots.entry((item.lang, item.key)).or_default();
        let side = match item.side {
            Side::Removed => &mut slot.removed,
            Side::Added => &mut slot.added,
        };
        if side.0 == 0 {
            side.1 = i;
        }
        side.0 = side.0.saturating_add(1);
    }
    let mut pairs: Vec<ItemPair> = slots
        .values()
        .filter(|s| s.removed.0 == 1 && s.added.0 == 1)
        .filter_map(|s| {
            Some(ItemPair {
                removed: *items.get(s.removed.1)?,
                added: *items.get(s.added.1)?,
            })
        })
        .collect();
    pairs.sort_unstable_by_key(|p| {
        (
            p.removed.file,
            p.removed.first_line,
            p.added.file,
            p.added.first_line,
        )
    });
    pairs
}

/// The span of an item.
fn span_of(item: &Item, side: SpanSide) -> Span {
    Span {
        file: item.file as usize,
        side,
        start: item.first_line as usize,
        len: item.lines as usize,
    }
}

/// One `moved_from` edge for each ordered (from-hunk, to-hunk) pair of item
/// pairs, `from` the hunk of the removed items (R71). `pairs` is in the order
/// `pair_items` gives. The evidence is the old span then the new span of each of
/// the first `MAX_EVIDENCE_ITEMS` item pairs, and `evidence_total` counts them
/// all. A pair inside one hunk, or with a hunk the list lacks, gives no edge.
pub(crate) fn move_edges(pairs: &[ItemPair], hunks: &[ModelHunk]) -> Vec<Edge> {
    let mut groups: BTreeMap<(u32, u32), (usize, Vec<Span>)> = BTreeMap::new();
    for p in pairs {
        let key = (p.removed.hunk, p.added.hunk);
        if key.0 == key.1 {
            continue;
        }
        let group = groups.entry(key).or_default();
        group.0 += 1;
        if group.0 <= MAX_EVIDENCE_ITEMS {
            group.1.push(span_of(&p.removed, SpanSide::Old));
            group.1.push(span_of(&p.added, SpanSide::New));
        }
    }
    groups
        .into_iter()
        .filter_map(|((from, to), (total, evidence))| {
            let from = hunks.get(usize::try_from(from).ok()?)?;
            let to = hunks.get(usize::try_from(to).ok()?)?;
            Edge::new(
                EdgeKind::MovedFrom,
                from.id.clone(),
                to.id.clone(),
                Provenance::Deterministic,
                evidence,
                total,
                None,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Tier;
    use crate::linediff::diff_lines;
    use crate::model::graph::{EdgeKind, Provenance, Span, SpanSide, finish};
    use crate::model::whitespace::line_starts;
    use crate::model::{ChangeKind, ContentKind, facts};
    use crate::parse::{Limits, Parsers, Verdict};
    use sha2::{Digest, Sha256};

    struct Blob {
        src: Vec<u8>,
        facts: SideFacts,
        starts: Vec<u32>,
    }

    fn blob(p: &mut Parsers, lang: Language, text: &str) -> Blob {
        let src = text.as_bytes();
        let (v, _, r) = p.parse_with(lang, src, Limits::DEFAULT, |t| {
            facts::extract(lang, t, src, facts::walk_cap(src.len()))
        });
        assert_eq!(
            v,
            Verdict::Clean,
            "does not parse clean: {:?}",
            text.chars().take(80).collect::<String>()
        );
        Blob {
            src: src.to_vec(),
            facts: r.flatten().unwrap_or_else(|| panic!("no facts")),
            starts: line_starts(src),
        }
    }

    fn u(n: usize) -> u32 {
        u32::try_from(n).expect("small")
    }

    /// The items of both sides of the real line diff of `old` and `new`: the
    /// removed ones (old side) and the added ones (new side).
    fn items_of(lang: Language, old: &str, new: &str) -> (Vec<Item>, Vec<Item>) {
        let mut p = Parsers::new();
        let (o, n) = (blob(&mut p, lang, old), blob(&mut p, lang, new));
        let hunks = diff_lines(old.as_bytes(), new.as_bytes());
        let old_ranges: Vec<(u32, u32, u32)> = hunks
            .iter()
            .enumerate()
            .filter(|(_, h)| h.old_len > 0)
            .map(|(i, h)| (u(i), u(h.old_start), u(h.old_len)))
            .collect();
        let new_ranges: Vec<(u32, u32, u32)> = hunks
            .iter()
            .enumerate()
            .filter(|(_, h)| h.new_len > 0)
            .map(|(i, h)| (u(i), u(h.new_start), u(h.new_len)))
            .collect();
        (
            items(
                lang,
                Side::Removed,
                &o.facts,
                &o.src,
                &o.starts,
                0,
                &old_ranges,
            ),
            items(
                lang,
                Side::Added,
                &n.facts,
                &n.src,
                &n.starts,
                1,
                &new_ranges,
            ),
        )
    }

    /// `(hunk, first line, line count)` of each item.
    fn shape(v: &[Item]) -> Vec<(u32, u32, u32)> {
        v.iter().map(|i| (i.hunk, i.first_line, i.lines)).collect()
    }

    const RS_A: &str = "fn a() {\n    let x = 1;\n}\n";
    const RS_B: &str = "fn b() {\n    let y = 2;\n}\n";
    const RS_C: &str = "fn c() {\n    let z = 3;\n}\n";
    const PY_A: &str = "def a():\n    x = 1\n    return x\n";
    const PY_B: &str = "def b():\n    y = 2\n    return y\n";

    /// One case: the language, the two texts, and the items expected on each side
    /// as `(hunk, first line, line count)`.
    struct Case {
        name: &'static str,
        lang: Language,
        old: String,
        new: String,
        removed: Vec<(u32, u32, u32)>,
        added: Vec<(u32, u32, u32)>,
    }

    fn case(
        name: &'static str,
        lang: Language,
        old: String,
        new: String,
        removed: &[(u32, u32, u32)],
        added: &[(u32, u32, u32)],
    ) -> Case {
        Case {
            name,
            lang,
            old,
            new,
            removed: removed.to_vec(),
            added: added.to_vec(),
        }
    }

    #[test]
    fn items_table() {
        let rust = Language::Rust;
        let py = Language::Python;
        let documented = "/// Adds one.\n#[inline]\nfn add_one(x: u32) -> u32 {\n    x + 1\n}\n";
        let imp = "impl S {\n    fn m(&self) {}\n}\n";
        let cases = vec![
            // ---- items ----
            case(
                "a whole function removed",
                rust,
                format!("use std::fmt;\n\n{RS_A}\n{RS_B}"),
                format!("use std::fmt;\n\n{RS_B}"),
                &[(0, 2, 3)],
                &[],
            ),
            case(
                "a doc comment and an attribute belong to the item",
                rust,
                format!("use std::fmt;\n\n{documented}\n{RS_B}"),
                format!("use std::fmt;\n\n{RS_B}"),
                &[(0, 2, 5)],
                &[],
            ),
            case(
                "two adjacent functions are two items",
                rust,
                format!("{RS_A}{RS_B}{RS_C}"),
                RS_C.to_owned(),
                &[(0, 0, 3), (0, 3, 3)],
                &[],
            ),
            case(
                "an impl block",
                rust,
                format!("struct S;\n\n{imp}\n{RS_B}"),
                format!("struct S;\n\n{RS_B}"),
                &[(0, 2, 3)],
                &[],
            ),
            case(
                "an added function is an added item",
                rust,
                format!("use std::fmt;\n\n{RS_B}"),
                format!("use std::fmt;\n\n{RS_A}\n{RS_B}"),
                &[],
                &[(0, 2, 3)],
            ),
            case(
                "a python function",
                py,
                format!("import os\n\n{PY_A}\n\n{PY_B}"),
                format!("import os\n\n{PY_B}"),
                &[(0, 2, 3)],
                &[],
            ),
            case(
                "a decorated python function",
                py,
                format!("import os\n\n@cached\ndef f(x):\n    return x\n\n\n{PY_B}"),
                format!("import os\n\n{PY_B}"),
                &[(0, 2, 3)],
                &[],
            ),
            case(
                "a python class with a comment above it",
                py,
                format!("import os\n\n# The holder.\nclass K:\n    size = 1\n\n\n{PY_B}"),
                format!("import os\n\n{PY_B}"),
                &[(0, 2, 3)],
                &[],
            ),
            case(
                "a replace hunk holds a removed and an added item",
                rust,
                format!("use std::fmt;\n\n{RS_A}"),
                "use std::fmt;\n\nconst Z: [u32; 2] = [\n    1,\n    2,\n];\n".to_owned(),
                &[(0, 2, 3)],
                &[(0, 2, 4)],
            ),
            // ---- not items ----
            case(
                "a one-line function",
                rust,
                format!("use std::fmt;\n\nfn one() {{}}\n\n{RS_B}"),
                format!("use std::fmt;\n\n{RS_B}"),
                &[],
                &[],
            ),
            case(
                "a use declaration",
                rust,
                format!("use std::fmt;\nuse std::io;\n\n{RS_B}"),
                format!("use std::fmt;\n\n{RS_B}"),
                &[],
                &[],
            ),
            case(
                "python statements",
                py,
                format!("import os\n\nX = 1\nY = 2\n\n{PY_B}"),
                format!("import os\n\n{PY_B}"),
                &[],
                &[],
            ),
            case(
                "two items on one line",
                rust,
                format!("use std::fmt;\n\nfn a() {{\n}} fn b() {{\n}}\n\n{RS_C}"),
                format!("use std::fmt;\n\n{RS_C}"),
                &[],
                &[],
            ),
            case(
                "an item the hunk cuts",
                rust,
                "fn a() {\n    let x = 1;\n    let y = 2;\n}\n".to_owned(),
                "fn a() {\n    let x = 1;\n}\n".to_owned(),
                &[],
                &[],
            ),
            case(
                "an item that starts in the hunk and ends after it",
                rust,
                "use std::fmt;\n\nfn a() {\n    let x = 1;\n    let y = 2;\n}\n".to_owned(),
                "use std::fmt;\n\nfn b() {\n    let x = 1;\n    let y = 2;\n}\n".to_owned(),
                &[],
                &[],
            ),
            case(
                "an item that starts before the hunk and ends in it",
                rust,
                "use std::fmt;\n\nfn a() {\n    let x = 1;\n}\n".to_owned(),
                "use std::fmt;\n\nfn a() {\n    let x = 1;\n} // done\n".to_owned(),
                &[],
                &[],
            ),
            case(
                "a function whose doc comment is not in the hunk",
                rust,
                "use std::fmt;\n\n/// Docs.\nfn a() {\n    let x = 1;\n}\n".to_owned(),
                "use std::fmt;\n\n/// Docs.\n".to_owned(),
                &[],
                &[],
            ),
            case(
                "a removed item next to an item that a later hunk cuts",
                rust,
                format!("{RS_A}\n{RS_B}"),
                "fn b() {\n    let y = 3;\n}\n".to_owned(),
                &[(0, 0, 3)],
                &[],
            ),
            case(
                "comments alone",
                rust,
                format!("use std::fmt;\n\n// note one\n// note two\n\n{RS_B}"),
                format!("use std::fmt;\n\n{RS_B}"),
                &[],
                &[],
            ),
            case(
                "decorations with no definition after them",
                rust,
                "use std::fmt;\n\n#[inline]\n// trailing note\n".to_owned(),
                "use std::fmt;\n\n".to_owned(),
                &[],
                &[],
            ),
        ];
        for c in cases {
            let (removed, added) = items_of(c.lang, &c.old, &c.new);
            assert_eq!(shape(&removed), c.removed, "{}: removed", c.name);
            assert_eq!(shape(&added), c.added, "{}: added", c.name);
            assert!(
                removed
                    .iter()
                    .all(|i| i.side == Side::Removed && i.file == 0),
                "{}",
                c.name
            );
            assert!(
                added.iter().all(|i| i.side == Side::Added && i.file == 1),
                "{}",
                c.name
            );
            assert!(
                removed.iter().chain(&added).all(|i| i.lang == c.lang),
                "{}",
                c.name
            );
        }
    }

    fn sha(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    #[test]
    fn a_key_is_the_hash_of_the_trimmed_bytes() {
        // The item has an attribute above it; the text between the first and the
        // last byte is hashed, and the blank lines and the line ending are not.
        let item = "#[inline]\nfn a() {\n    let x = 1;\n}";
        let old = format!("use std::fmt;\n\n{item}\n\n{RS_B}");
        let new = format!("use std::fmt;\n\n{RS_B}");
        let (removed, _) = items_of(Language::Rust, &old, &new);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].key, sha(item.as_bytes()));
        // The same item indented and with trailing blanks on its last line keeps
        // the bytes between its first and last non-blank byte.
        let old = format!("use std::fmt;\n\n{item}   \n\n{RS_B}");
        let (removed, _) = items_of(Language::Rust, &old, &new);
        assert_eq!(shape(&removed), [(0, 2, 4)]);
        assert_eq!(removed[0].key, sha(item.as_bytes()));
    }

    #[test]
    fn crlf_item_keys_keep_the_carriage_returns() {
        let lf = "fn a() {\n    let x = 1;\n}";
        let crlf = lf.replace('\n', "\r\n");
        let old = format!(
            "use std::fmt;\r\n\r\n{crlf}\r\n\r\n{}",
            RS_B.replace('\n', "\r\n")
        );
        let new = format!("use std::fmt;\r\n\r\n{}", RS_B.replace('\n', "\r\n"));
        let (removed, _) = items_of(Language::Rust, &old, &new);
        assert_eq!(shape(&removed), [(0, 2, 3)]);
        assert_eq!(removed[0].key, sha(crlf.as_bytes()));
        assert_ne!(removed[0].key, sha(lf.as_bytes()));
    }

    fn item(side: Side, lang: Language, key: u8, file: u32, hunk: u32, first: u32) -> Item {
        Item {
            side,
            lang,
            key: [key; 32],
            hunk,
            first_line: first,
            lines: 3,
            file,
        }
    }

    fn rm(key: u8, file: u32, hunk: u32, first: u32) -> Item {
        item(Side::Removed, Language::Rust, key, file, hunk, first)
    }

    fn ad(key: u8, file: u32, hunk: u32, first: u32) -> Item {
        item(Side::Added, Language::Rust, key, file, hunk, first)
    }

    /// `(file, first line)` of a removed item and of its added item.
    type PairAt = ((u32, u32), (u32, u32));

    /// The pairs of `items`, by position.
    fn pairs(items: &[Item]) -> Vec<PairAt> {
        pair_items(items)
            .iter()
            .map(|p| {
                (
                    (p.removed.file, p.removed.first_line),
                    (p.added.file, p.added.first_line),
                )
            })
            .collect()
    }

    #[test]
    fn pairing_table() {
        let py = |key, side, file, first| item(side, Language::Python, key, file, 0, first);
        let cases: Vec<(&str, Vec<Item>, Vec<PairAt>)> = vec![
            (
                "once on each side pairs",
                vec![rm(1, 0, 0, 5), ad(1, 1, 1, 7)],
                vec![((0, 5), (1, 7))],
            ),
            (
                "inside one file pairs",
                vec![rm(1, 0, 0, 5), ad(1, 0, 1, 40)],
                vec![((0, 5), (0, 40))],
            ),
            (
                "two equal removed items do not pair",
                vec![rm(1, 0, 0, 5), rm(1, 2, 3, 9), ad(1, 1, 1, 7)],
                vec![],
            ),
            (
                "two equal added items do not pair",
                vec![rm(1, 0, 0, 5), ad(1, 1, 1, 7), ad(1, 2, 3, 9)],
                vec![],
            ),
            (
                "two equal on each side do not pair",
                vec![
                    rm(1, 0, 0, 5),
                    rm(1, 0, 0, 9),
                    ad(1, 1, 1, 7),
                    ad(1, 1, 1, 12),
                ],
                vec![],
            ),
            (
                "a removed item with no added twin has no pair",
                vec![rm(1, 0, 0, 5), ad(2, 1, 1, 7)],
                vec![],
            ),
            (
                "the same key in two languages does not pair",
                vec![rm(1, 0, 0, 5), py(1, Side::Added, 1, 7)],
                vec![],
            ),
            (
                "two keys give two pairs, sorted by the removed file and line",
                vec![
                    ad(2, 5, 4, 1),
                    rm(2, 3, 0, 8),
                    ad(1, 6, 4, 2),
                    rm(1, 3, 0, 2),
                ],
                vec![((3, 2), (6, 2)), ((3, 8), (5, 1))],
            ),
            (
                "an item that repeats once on each side pairs only its own key",
                vec![
                    rm(1, 0, 0, 1),
                    rm(2, 0, 0, 6),
                    rm(2, 0, 0, 11),
                    ad(1, 1, 1, 3),
                    ad(2, 1, 1, 9),
                ],
                vec![((0, 1), (1, 3))],
            ),
        ];
        for (name, items, want) in cases {
            assert_eq!(pairs(&items), want, "{name}");
        }
    }

    fn model_hunk(id: &str, file: usize) -> ModelHunk {
        ModelHunk {
            id: id.to_owned(),
            fingerprint: String::new(),
            file,
            old_start: 0,
            old_len: 1,
            new_start: 0,
            new_len: 1,
            change_kind: ChangeKind::Edit,
            content_kind: ContentKind::Code,
            tier: Tier::T2,
            flags: Vec::new(),
            confidence_milli: None,
        }
    }

    fn hunks_h(n: usize) -> Vec<ModelHunk> {
        (0..n).map(|i| model_hunk(&format!("h{i}"), i)).collect()
    }

    #[test]
    fn one_removed_and_one_added_item_in_the_same_hunk_make_no_edge() {
        let items = [rm(1, 0, 2, 3), ad(1, 0, 2, 20)];
        let p = pair_items(&items);
        assert_eq!(p.len(), 1, "the pair exists; only the edge is refused");
        assert!(move_edges(&p, &hunks_h(3)).is_empty());
        // The control: the added item in another hunk gives the edge.
        let items = [rm(1, 0, 2, 3), ad(1, 0, 1, 20)];
        let edges = move_edges(&pair_items(&items), &hunks_h(3));
        assert_eq!(edges.len(), 1);
        assert_eq!((edges[0].from.as_str(), edges[0].to.as_str()), ("h2", "h1"));
    }

    #[test]
    fn an_edge_per_hunk_pair_with_alternating_spans_capped_at_32_items() {
        // 50 item pairs from hunk 0 to hunk 1, and 2 from hunk 0 to hunk 2. The
        // removed items are in file 7 at lines 100, 110, ... and the added items
        // in file 8 at lines that run the other way, so the order of the
        // evidence is the order of the removed side.
        let mut items = Vec::new();
        for i in 0..50u32 {
            items.push(rm(u8::try_from(i).expect("key"), 7, 0, 100 + 10 * i));
            items.push(ad(u8::try_from(i).expect("key"), 8, 1, 1000 - 10 * i));
        }
        for i in 50..52u32 {
            items.push(rm(u8::try_from(i).expect("key"), 7, 0, 100 + 10 * i));
            items.push(ad(u8::try_from(i).expect("key"), 9, 2, 5 * i));
        }
        let (_, edges) = finish(Vec::new(), move_edges(&pair_items(&items), &hunks_h(3)));
        assert_eq!(edges.len(), 2, "one edge per hunk pair: {edges:?}");
        let e = &edges[0];
        assert_eq!((e.from.as_str(), e.to.as_str()), ("h0", "h1"));
        assert_eq!(e.kind, EdgeKind::MovedFrom);
        assert_eq!(e.provenance, Provenance::Deterministic);
        assert_eq!(e.scope, None);
        assert_eq!(e.evidence_total, 50, "the total is exact");
        assert_eq!(e.evidence.len(), 64, "32 item pairs, two spans each");
        for (i, pair) in e.evidence.chunks(2).enumerate() {
            let i = u32::try_from(i).expect("small");
            let old = Span {
                file: 7,
                side: SpanSide::Old,
                start: usize::try_from(100 + 10 * i).expect("start"),
                len: 3,
            };
            let new = Span {
                file: 8,
                side: SpanSide::New,
                start: usize::try_from(1000 - 10 * i).expect("start"),
                len: 3,
            };
            assert_eq!(pair, [old, new], "item pair {i}");
        }
        let small = &edges[1];
        assert_eq!((small.from.as_str(), small.to.as_str()), ("h0", "h2"));
        assert_eq!(small.evidence_total, 2);
        assert_eq!(small.evidence.len(), 4);
    }

    #[test]
    fn an_item_pair_with_no_hunk_in_the_model_makes_no_edge() {
        // A hunk index past the list is skipped, not a panic.
        let items = [rm(1, 0, 9, 3), ad(1, 0, 1, 20)];
        assert!(move_edges(&pair_items(&items), &hunks_h(3)).is_empty());
    }
}
