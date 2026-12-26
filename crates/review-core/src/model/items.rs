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

use super::ModelHunk;
use super::facts::SideFacts;
use super::graph::Edge;
use super::language::Language;
use super::moves::Side;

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

/// The items of one side (R71). `ranges` is `(hunk, first line, line count)` of
/// each hunk that has lines on this side, sorted by first line. Stub: no items.
pub(crate) fn items(
    _lang: Language,
    _side: Side,
    _facts: &SideFacts,
    _src: &[u8],
    _starts: &[u32],
    _file: u32,
    _ranges: &[(u32, u32, u32)],
) -> Vec<Item> {
    Vec::new()
}

/// The pairs of removed and added items whose key is exactly once on each side,
/// sorted by (removed file, removed first line). Stub: no pairs.
pub(crate) fn pair_items(_items: &[Item]) -> Vec<ItemPair> {
    Vec::new()
}

/// One `moved_from` edge for each ordered (from-hunk, to-hunk) pair of item
/// pairs, `from` the hunk of the removed items. `pairs` is in the order
/// `pair_items` gives. Stub: no edges.
pub(crate) fn move_edges(_pairs: &[ItemPair], _hunks: &[ModelHunk]) -> Vec<Edge> {
    Vec::new()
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
                format!("use std::fmt;\n\n#[inline]\n// trailing note\n"),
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

    /// The pairs as `(removed (file, first line), added (file, first line))`.
    fn pairs(items: &[Item]) -> Vec<((u32, u32), (u32, u32))> {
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
        let cases: Vec<(&str, Vec<Item>, Vec<((u32, u32), (u32, u32))>)> = vec![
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
