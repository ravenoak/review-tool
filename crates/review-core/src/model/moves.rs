//! `moved` candidates and their pairing (ADR 0023, R64).
//!
//! A hunk is a candidate if it is a pure removal or a pure insertion whose
//! blank-trimmed bytes tile into whole root children of the file, at least one
//! a definition and the rest definitions or decorations (comments, Rust
//! attributes). Its key is the language and a SHA-256 over those bytes. A
//! removal pairs with an insertion only if the key occurs exactly once among
//! the removals and exactly once among the insertions of the whole model.
//!
//! `candidate` looks a hunk up with binary search and then reads only the
//! children inside it, so the work for a hunk is `O(log n)` plus the children
//! and bytes the hunk holds. Hunks of one side are disjoint, so a whole side
//! costs `O(n + bytes)`.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use super::facts::{Class, SideFacts};
use super::language::Language;
use super::whitespace::byte_range;
use crate::linediff::LineHunk;

/// Which blob a candidate was cut from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Side {
    /// A pure removal: the bytes are the old blob's.
    Removed,
    /// A pure insertion: the bytes are the new blob's.
    Added,
}

/// A hunk that tiles into whole definitions (R64).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub side: Side,
    pub lang: Language,
    /// SHA-256 over the trimmed bytes.
    pub key: [u8; 32],
    /// The length of the trimmed bytes.
    pub bytes: u32,
}

/// ASCII whitespace as R63 and R64 mean it.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// R64: is `h` a candidate? `facts`, `src` and `starts` are those of the side the
/// hunk is on (old for `Removed`, new for `Added`).
///
/// The work is `O(log n)` for the lookup, plus the children inside the hunk and
/// the bytes it holds. It never scans the children outside it.
pub(crate) fn candidate(
    lang: Language,
    side: Side,
    facts: &SideFacts,
    src: &[u8],
    starts: &[u32],
    h: &LineHunk,
) -> Option<Candidate> {
    let (first_line, count) = match side {
        Side::Removed if h.old_len > 0 && h.new_len == 0 => (h.old_start, h.old_len),
        Side::Added if h.new_len > 0 && h.old_len == 0 => (h.new_start, h.new_len),
        _ => return None,
    };
    let range = byte_range(starts, src.len(), first_line, count);
    let body = src.get(range.clone())?;
    // Trim whitespace-only lines at both ends: the first and last byte that is
    // not whitespace bound the item, and the key starts at the first line's start.
    let lead = body.iter().position(|&b| !is_space(b))?;
    let last = body.iter().rposition(|&b| !is_space(b))?;
    let first = range.start.checked_add(lead)?;
    let last_end = range.start.checked_add(last)?.checked_add(1)?;
    let line_start = range.start
        + body
            .get(..lead)?
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |p| p + 1);
    // At least 2 lines must remain: a newline between the first and last byte.
    if !src.get(first..last_end)?.contains(&b'\n') {
        return None;
    }
    // Tile: the children whose start is in `first..last_end`, found by two
    // binary searches. The first must start at `first`, the last must end at
    // `last_end` once the whitespace it carries is trimmed (a Rust `///` comment
    // includes its line ending), and only whitespace may lie between neighbours.
    let children = &facts.children;
    let from = children.partition_point(|c| (c.start as usize) < first);
    let to = children.partition_point(|c| (c.start as usize) < last_end);
    let tile = children.get(from..to)?;
    if tile.first()?.start as usize != first {
        return None;
    }
    let tail = tile.last()?;
    let tail_text = src.get(tail.start as usize..tail.end as usize)?;
    let tail_end =
        (tail.start as usize).checked_add(tail_text.iter().rposition(|&b| !is_space(b))?)? + 1;
    if tail_end != last_end {
        return None;
    }
    let mut has_definition = false;
    let mut prev_end: Option<usize> = None;
    for c in tile {
        match c.class {
            Class::Definition => has_definition = true,
            Class::Decoration => {}
            Class::Other => return None,
        }
        if let Some(end) = prev_end
            && !src.get(end..c.start as usize)?.iter().all(|&b| is_space(b))
        {
            return None;
        }
        prev_end = Some(c.end as usize);
    }
    if !has_definition {
        return None;
    }
    let trimmed = src.get(line_start..last_end)?;
    Some(Candidate {
        side,
        lang,
        key: Sha256::digest(trimmed).into(),
        bytes: u32::try_from(trimmed.len()).ok()?,
    })
}

/// How many candidates of a key are on each side, and the first index of each.
#[derive(Default)]
struct Slot {
    removed: (u32, usize),
    added: (u32, usize),
}

/// Pair removals with insertions that have the same (language, key), each exactly
/// once on its side. `c` has one entry per hunk of the model, in model order.
/// Returns `(removed_index, added_index)` sorted by `removed_index`.
pub(crate) fn pair_moves(c: &[Option<Candidate>]) -> Vec<(usize, usize)> {
    let mut slots: BTreeMap<(Language, [u8; 32]), Slot> = BTreeMap::new();
    for (i, cand) in c.iter().enumerate() {
        let Some(cand) = cand else { continue };
        let slot = slots.entry((cand.lang, cand.key)).or_default();
        let side = match cand.side {
            Side::Removed => &mut slot.removed,
            Side::Added => &mut slot.added,
        };
        if side.0 == 0 {
            side.1 = i;
        }
        side.0 = side.0.saturating_add(1);
    }
    let mut pairs: Vec<(usize, usize)> = slots
        .values()
        .filter(|s| s.removed.0 == 1 && s.added.0 == 1)
        .map(|s| (s.removed.1, s.added.1))
        .collect();
    pairs.sort_unstable();
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linediff::diff_lines;
    use crate::model::facts;
    use crate::model::whitespace::line_starts;
    use crate::parse::{Limits, Parsers, Verdict};
    use sha2::{Digest, Sha256};

    /// One blob: its bytes, facts and line starts.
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

    fn cand(lang: Language, side: Side, b: &Blob, h: &LineHunk) -> Option<Candidate> {
        candidate(lang, side, &b.facts, &b.src, &b.starts, h)
    }

    fn removed(h: &LineHunk) -> bool {
        h.old_len > 0 && h.new_len == 0
    }

    fn added(h: &LineHunk) -> bool {
        h.new_len > 0 && h.old_len == 0
    }

    /// One entry per hunk of the real line diff, in order: the candidate on the
    /// side the hunk is on (`Removed` for a pure removal, `Added` for a pure
    /// insertion), and `None` for any other hunk.
    fn per_hunk(lang: Language, old: &str, new: &str) -> Vec<Option<Candidate>> {
        let mut p = Parsers::new();
        let (o, n) = (blob(&mut p, lang, old), blob(&mut p, lang, new));
        diff_lines(old.as_bytes(), new.as_bytes())
            .iter()
            .map(|h| {
                if removed(h) {
                    cand(lang, Side::Removed, &o, h)
                } else if added(h) {
                    cand(lang, Side::Added, &n, h)
                } else {
                    None
                }
            })
            .collect()
    }

    /// The candidates of a pure removal of `text` (a whole file deleted) or a
    /// pure insertion of it (a whole file created): one whole-file hunk.
    fn whole_file(lang: Language, side: Side, text: &str) -> Option<Candidate> {
        let mut p = Parsers::new();
        let b = blob(&mut p, lang, text);
        let n = b.starts.len();
        let h = match side {
            Side::Removed => LineHunk {
                old_start: 0,
                old_len: n,
                new_start: 0,
                new_len: 0,
            },
            Side::Added => LineHunk {
                old_start: 0,
                old_len: 0,
                new_start: 0,
                new_len: n,
            },
        };
        cand(lang, side, &b, &h)
    }

    /// A hunk of `len` lines of `old` from line `start`, as a pure removal.
    fn removal_of(lang: Language, text: &str, start: usize, len: usize) -> Option<Candidate> {
        let mut p = Parsers::new();
        let b = blob(&mut p, lang, text);
        let h = LineHunk {
            old_start: start,
            old_len: len,
            new_start: 0,
            new_len: 0,
        };
        cand(lang, Side::Removed, &b, &h)
    }

    fn sha(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    const RS_A: &str = "fn a() {\n    let x = 1;\n}\n";
    const RS_B: &str = "fn b() {\n    let y = 2;\n}\n";
    const RS_C: &str = "fn c() {\n    let z = 3;\n}\n";
    const PY_A: &str = "def a():\n    x = 1\n    return x\n";
    const PY_B: &str = "def b():\n    y = 2\n    return y\n";
    const PY_C: &str = "def c():\n    z = 3\n    return z\n";

    /// The model order for one file: its per-hunk candidates.
    fn pairs_of(c: &[Option<Candidate>]) -> Vec<(usize, usize)> {
        pair_moves(c)
    }

    /// `a`, `b`, `c` in order and then `b`, `c`, `a`: `a` moved to the end.
    fn moved_a(lang: Language, a: &str, b: &str, c: &str) -> Vec<Option<Candidate>> {
        let old = format!("{a}\n{b}\n{c}");
        let new = format!("{b}\n{c}\n{a}");
        per_hunk(lang, &old, &new)
    }

    #[test]
    fn a_function_moved_within_a_file_is_paired() {
        for (name, lang, a, b, c) in [
            ("rust", Language::Rust, RS_A, RS_B, RS_C),
            ("python", Language::Python, PY_A, PY_B, PY_C),
        ] {
            let cs = moved_a(lang, a, b, c);
            assert_eq!(cs.len(), 2, "{name}: a removal and an insertion");
            assert_eq!(pairs_of(&cs), vec![(0, 1)], "{name}: {cs:?}");
        }
    }

    #[test]
    fn a_moved_pair_of_adjacent_items_is_paired() {
        let rs_d = "fn d() {\n    let w = 4;\n}\n";
        let rs_e = "fn e() {\n    let v = 5;\n}\n";
        let py_d = "def d():\n    w = 4\n    return w\n";
        let py_e = "def e():\n    v = 5\n    return v\n";
        for (name, lang, [a, b, c, d, e]) in [
            ("rust", Language::Rust, [RS_A, RS_B, RS_C, rs_d, rs_e]),
            ("python", Language::Python, [PY_A, PY_B, PY_C, py_d, py_e]),
        ] {
            // `a` and `b` move together from before `c`, `d` and `e` to after them.
            let old = format!("{a}\n{b}\n{c}\n{d}\n{e}");
            let new = format!("{c}\n{d}\n{e}\n{a}\n{b}");
            let cs = per_hunk(lang, &old, &new);
            assert_eq!(cs.len(), 2, "{name}");
            assert_eq!(pairs_of(&cs), vec![(0, 1)], "{name}: {cs:?}");
            // The key is the two items with the blank line between them.
            let both = format!("{a}\n{b}");
            let want = sha(both.trim_end().as_bytes());
            assert_eq!(cs[0].as_ref().map(|c| c.key), Some(want), "{name}");
        }
    }

    #[test]
    fn a_class_with_decorator_and_a_function_with_attribute_and_doc_move_whole() {
        let rs_item = "/// Adds one.\n#[inline]\nfn add_one(x: u32) -> u32 {\n    x + 1\n}\n";
        let py_item = "@register\nclass Holder:\n    size = 1\n    name = 'a'\n";
        for (name, lang, item, b, c) in [
            ("rust", Language::Rust, rs_item, RS_B, RS_C),
            ("python", Language::Python, py_item, PY_B, PY_C),
        ] {
            let cs = moved_a(lang, item, b, c);
            assert_eq!(cs.len(), 2, "{name}");
            assert_eq!(pairs_of(&cs), vec![(0, 1)], "{name}: {cs:?}");
        }
        // A comment that travels with the item is part of the tile too.
        let commented = "// Keep this note.\nfn noted() {\n    let q = 5;\n}\n";
        let cs = moved_a(Language::Rust, commented, RS_B, RS_C);
        assert_eq!(pairs_of(&cs), vec![(0, 1)], "{cs:?}");
    }

    #[test]
    fn a_hunk_that_cuts_an_item_is_not_a_candidate() {
        // Real diff: two inner lines of a function are removed.
        let old = "fn a() {\n    let x = 1;\n    let y = 2;\n    let z = 3;\n}\n";
        let new = "fn a() {\n    let x = 1;\n}\n";
        let cs = per_hunk(Language::Rust, old, new);
        assert_eq!(cs, vec![None], "a hunk inside a function");
        // A hunk that starts at an item and ends inside the next one.
        let two = format!("{RS_A}\n{RS_B}");
        assert_eq!(
            removal_of(Language::Rust, &two, 0, 5),
            None,
            "ends inside b"
        );
        // A hunk that starts inside an item and ends at its end.
        assert_eq!(
            removal_of(Language::Rust, &two, 1, 3),
            None,
            "starts inside a"
        );
        // The whole of both items does tile.
        assert!(removal_of(Language::Rust, &two, 0, 7).is_some());
        // Python: the same, for a method body.
        let py =
            "class K:\n    def m(self):\n        return 1\n\n    def n(self):\n        return 2\n";
        assert_eq!(
            removal_of(Language::Python, py, 1, 2),
            None,
            "a method is not a root child"
        );
        assert_eq!(removal_of(Language::Python, py, 0, 3), None, "half a class");
    }

    #[test]
    fn a_hunk_with_an_import_or_a_statement_is_not_a_candidate() {
        // An import, then an item, removed together.
        let rs = format!("use std::fmt;\n{RS_A}\n{RS_B}");
        let only_b = per_hunk(Language::Rust, &rs, &format!("use std::fmt;\n{RS_A}"));
        assert!(only_b.iter().all(Option::is_some), "b alone: {only_b:?}");
        let with_use = per_hunk(Language::Rust, &rs, RS_B);
        assert_eq!(with_use, vec![None], "use + a");
        // A top-level statement (a `const` item is a definition, a `use` is not).
        let rs_mod = format!("mod m;\n{RS_A}");
        assert_eq!(removal_of(Language::Rust, &rs_mod, 0, 5), None, "`mod m;`");
        assert_eq!(
            removal_of(
                Language::Rust,
                &format!("#![allow(dead_code)]\n{RS_A}"),
                0,
                5
            ),
            None,
            "inner attribute"
        );
        // Python: an import and a statement.
        let py = format!("import os\n\n{PY_A}\n{PY_B}");
        assert_eq!(
            removal_of(Language::Python, &py, 0, 6),
            None,
            "import + def"
        );
        let py_stmt = format!("X = 1\n{PY_A}");
        assert_eq!(
            removal_of(Language::Python, &py_stmt, 0, 4),
            None,
            "statement + def"
        );
        // Comments and attributes alone are not a candidate: no definition.
        let notes = "// one\n// two\nfn z() {\n}\n";
        assert_eq!(
            removal_of(Language::Rust, notes, 0, 2),
            None,
            "comments only"
        );
        let attrs = "#[a]\n#[b]\nfn z() {\n}\n";
        assert_eq!(
            removal_of(Language::Rust, attrs, 0, 2),
            None,
            "attributes only"
        );
        // Control: the same item alone is a candidate.
        assert!(removal_of(Language::Rust, RS_A, 0, 3).is_some());
        assert!(removal_of(Language::Python, PY_A, 0, 3).is_some());
    }

    #[test]
    fn a_one_line_item_is_not_a_candidate() {
        let rs = "fn a() {}\nfn b() {}\n";
        assert_eq!(removal_of(Language::Rust, rs, 0, 1), None);
        let py = "def a(): pass\ndef b(): pass\n";
        assert_eq!(removal_of(Language::Python, py, 0, 1), None);
        // Two one-line items are two lines, and each is a definition.
        assert!(removal_of(Language::Rust, rs, 0, 2).is_some());
        // A one-line item with blank lines around it is still one line.
        let padded = "\n\nfn a() {}\n\n\n";
        assert_eq!(removal_of(Language::Rust, padded, 0, 5), None);
    }

    #[test]
    fn a_replace_hunk_is_not_a_candidate() {
        let old = format!("{RS_A}\n{RS_B}");
        let new = format!("{RS_C}\n{RS_B}");
        let mut p = Parsers::new();
        let (o, n) = (
            blob(&mut p, Language::Rust, &old),
            blob(&mut p, Language::Rust, &new),
        );
        let hunks = diff_lines(old.as_bytes(), new.as_bytes());
        assert_eq!(hunks.len(), 1);
        let h = &hunks[0];
        assert!(h.old_len > 0 && h.new_len > 0, "a replace hunk: {h:?}");
        assert_eq!(cand(Language::Rust, Side::Removed, &o, h), None);
        assert_eq!(cand(Language::Rust, Side::Added, &n, h), None);
        // A replace hunk that covers a whole item on each side (every line
        // differs, so the diff does not keep a shared `}` out of it).
        let (py_old, py_new) = (format!("{PY_A}\n{PY_B}"), format!("{PY_C}\n{PY_B}"));
        let mut p = Parsers::new();
        let (po, pn) = (
            blob(&mut p, Language::Python, &py_old),
            blob(&mut p, Language::Python, &py_new),
        );
        let hunks = diff_lines(py_old.as_bytes(), py_new.as_bytes());
        assert_eq!(hunks.len(), 1);
        let h = &hunks[0];
        assert_eq!(
            (h.old_len, h.new_len),
            (3, 3),
            "a whole-item replace: {h:?}"
        );
        assert_eq!(cand(Language::Python, Side::Removed, &po, h), None);
        assert_eq!(cand(Language::Python, Side::Added, &pn, h), None);
        // Control: the same lines as a pure removal are a candidate.
        let rm = LineHunk { new_len: 0, ..*h };
        assert!(cand(Language::Python, Side::Removed, &po, &rm).is_some());
        // The same item removed alone is a candidate (the positive control).
        let gone = per_hunk(Language::Rust, &old, RS_B);
        assert_eq!(gone.len(), 1);
        assert!(gone[0].is_some(), "{gone:?}");
        // A zero-line hunk is not a candidate on either side.
        let zero = LineHunk {
            old_start: 0,
            old_len: 0,
            new_start: 0,
            new_len: 0,
        };
        assert_eq!(cand(Language::Rust, Side::Removed, &o, &zero), None);
        assert_eq!(cand(Language::Rust, Side::Added, &n, &zero), None);
        // A pure removal does not count as an insertion, nor the reverse.
        let rm = LineHunk {
            old_start: 0,
            old_len: 3,
            new_start: 0,
            new_len: 0,
        };
        assert!(cand(Language::Rust, Side::Removed, &o, &rm).is_some());
        assert_eq!(cand(Language::Rust, Side::Added, &o, &rm), None);
    }

    /// A candidate with a made-up key, for the pairing rules.
    fn fake(side: Side, lang: Language, id: u8) -> Option<Candidate> {
        Some(Candidate {
            side,
            lang,
            key: [id; 32],
            bytes: 10,
        })
    }

    #[test]
    fn the_same_item_twice_removed_is_not_paired() {
        use Language::Rust;
        use Side::{Added, Removed};
        let twice_removed = [
            fake(Removed, Rust, 1),
            fake(Removed, Rust, 1),
            fake(Added, Rust, 1),
        ];
        assert_eq!(pair_moves(&twice_removed), vec![]);
        let twice_added = [
            fake(Removed, Rust, 1),
            fake(Added, Rust, 1),
            fake(Added, Rust, 1),
        ];
        assert_eq!(pair_moves(&twice_added), vec![]);
        // Control: once each pairs, and an unrelated key beside it does not matter.
        let once = [
            fake(Removed, Rust, 1),
            fake(Added, Rust, 1),
            fake(Added, Rust, 2),
        ];
        assert_eq!(pair_moves(&once), vec![(0, 1)]);
        // Real bytes: the twin sits in two files, and a third file adds one copy.
        let removed_a = whole_file(Language::Rust, Side::Removed, RS_A);
        let added_a = whole_file(Language::Rust, Side::Added, RS_A);
        assert!(removed_a.is_some() && added_a.is_some());
        assert_eq!(
            pair_moves(&[removed_a.clone(), removed_a.clone(), added_a.clone()]),
            vec![]
        );
        assert_eq!(
            pair_moves(&[removed_a.clone(), added_a.clone(), added_a.clone()]),
            vec![]
        );
        assert_eq!(pair_moves(&[removed_a, added_a]), vec![(0, 1)]);
    }

    #[test]
    fn the_same_bytes_in_two_languages_do_not_pair() {
        use Side::{Added, Removed};
        let c = [
            fake(Removed, Language::Rust, 7),
            fake(Added, Language::Python, 7),
        ];
        assert_eq!(pair_moves(&c), vec![]);
        // Control: the same key in one language pairs, in either language.
        for lang in [Language::Rust, Language::Python] {
            let c = [fake(Removed, lang, 7), fake(Added, lang, 7)];
            assert_eq!(pair_moves(&c), vec![(0, 1)], "{lang:?}");
        }
        // A key held by both languages pairs inside each language only.
        let c = [
            fake(Removed, Language::Rust, 7),
            fake(Removed, Language::Python, 7),
            fake(Added, Language::Python, 7),
            fake(Added, Language::Rust, 7),
        ];
        assert_eq!(pair_moves(&c), vec![(0, 3), (1, 2)]);
    }

    #[test]
    fn pairing_ignores_order_and_is_stable() {
        use Side::{Added, Removed};
        // (side, language, key id): three clean pairs, an ambiguous key, an
        // orphan on each side, and a `None`.
        let items: Vec<Option<(Side, Language, u8)>> = vec![
            Some((Removed, Language::Rust, 1)),
            Some((Added, Language::Rust, 1)),
            Some((Removed, Language::Python, 2)),
            Some((Added, Language::Python, 2)),
            Some((Added, Language::Rust, 3)),
            Some((Removed, Language::Rust, 3)),
            Some((Removed, Language::Rust, 4)),
            Some((Removed, Language::Rust, 4)),
            Some((Added, Language::Rust, 4)),
            Some((Removed, Language::Rust, 5)),
            Some((Added, Language::Rust, 6)),
            None,
        ];
        // The pairs of an ordering, as (key id, language) of each pair.
        let content = |order: &[usize]| {
            let cs: Vec<Option<Candidate>> = order
                .iter()
                .map(|&i| items[i].and_then(|(s, l, k)| fake(s, l, k)))
                .collect();
            let pairs = pair_moves(&cs);
            assert_eq!(pairs, pair_moves(&cs), "the same input twice");
            assert!(
                pairs.windows(2).all(|w| w[0].0 < w[1].0),
                "sorted: {pairs:?}"
            );
            let mut out: Vec<(u8, Language)> = pairs
                .iter()
                .map(|&(r, a)| {
                    let (rc, ac) = (cs[r].as_ref().unwrap(), cs[a].as_ref().unwrap());
                    assert_eq!((rc.side, ac.side), (Removed, Added));
                    assert_eq!((rc.key, rc.lang), (ac.key, ac.lang));
                    (rc.key[0], rc.lang)
                })
                .collect();
            out.sort();
            out
        };
        let n = items.len();
        let identity: Vec<usize> = (0..n).collect();
        let want = content(&identity);
        assert_eq!(
            want,
            vec![
                (1, Language::Rust),
                (2, Language::Python),
                (3, Language::Rust)
            ]
        );
        let mut orders: Vec<Vec<usize>> = vec![(0..n).rev().collect()];
        for k in 1..n {
            orders.push((0..n).map(|i| (i + k) % n).collect());
        }
        // A fixed multiplicative shuffle (n = 12 is coprime to 5, 7 and 11).
        for m in [5usize, 7, 11] {
            orders.push((0..n).map(|i| (i * m) % n).collect());
        }
        for order in &orders {
            assert_eq!(content(order), want, "order {order:?}");
        }
    }

    #[test]
    fn a_cross_file_move_is_paired() {
        for (name, lang, a, b, c) in [
            ("rust", Language::Rust, RS_A, RS_B, RS_C),
            ("python", Language::Python, PY_A, PY_B, PY_C),
        ] {
            // File one loses `a`. File two gains it. Both are pure hunks.
            let one = per_hunk(lang, &format!("{a}\n{b}"), b);
            let two = per_hunk(lang, c, &format!("{c}\n{a}"));
            assert_eq!((one.len(), two.len()), (1, 1), "{name}");
            let all: Vec<Option<Candidate>> = one.into_iter().chain(two).collect();
            assert_eq!(pair_moves(&all), vec![(0, 1)], "{name}: {all:?}");
        }
    }

    #[test]
    fn a_whole_file_hunk_of_only_definitions_is_a_candidate() {
        let rs = "// Helpers.\nfn a() {\n    let x = 1;\n}\n\n#[derive(Debug)]\nstruct S {\n    n: u32,\n}\n";
        let r = whole_file(Language::Rust, Side::Removed, rs);
        let w = whole_file(Language::Rust, Side::Added, rs);
        assert!(r.is_some() && w.is_some());
        assert_eq!(pair_moves(&[r, w]), vec![(0, 1)]);
        let py = "def a():\n    return 1\n\n\n@dec\nclass K:\n    n = 1\n";
        assert!(whole_file(Language::Python, Side::Removed, py).is_some());
        // The same bytes are a candidate on either side, with the same key.
        let r = whole_file(Language::Python, Side::Removed, py).unwrap();
        let w = whole_file(Language::Python, Side::Added, py).unwrap();
        assert_eq!((r.key, r.bytes), (w.key, w.bytes));
    }

    #[test]
    fn a_whole_file_hunk_with_an_import_is_not() {
        let rs = "use std::fmt;\n\nfn a() {\n    let x = 1;\n}\n";
        assert_eq!(whole_file(Language::Rust, Side::Removed, rs), None);
        assert_eq!(whole_file(Language::Rust, Side::Added, rs), None);
        let py = "import os\n\n\ndef a():\n    return 1\n";
        assert_eq!(whole_file(Language::Python, Side::Removed, py), None);
        assert_eq!(whole_file(Language::Python, Side::Added, py), None);
        // A trailing statement spoils a Python file as well.
        let py_tail = "def a():\n    return 1\n\nmain()\n";
        assert_eq!(whole_file(Language::Python, Side::Removed, py_tail), None);
    }

    #[test]
    fn blank_lines_around_the_item_are_trimmed() {
        let item = "fn a() {\n    let x = 1;\n}";
        let plain = removal_of(Language::Rust, &format!("{item}\n"), 0, 3)
            .unwrap_or_else(|| panic!("the item alone"));
        assert_eq!(plain.key, sha(item.as_bytes()));
        assert_eq!(plain.bytes as usize, item.len());
        // Blank and whitespace-only lines before and after, one hunk.
        let padded = format!("\n  \n\t\n{item}\n\n   \n\n");
        let n = padded.matches('\n').count();
        let got =
            removal_of(Language::Rust, &padded, 0, n).unwrap_or_else(|| panic!("the padded item"));
        assert_eq!(got, plain);
        // Only the trailing blank, or only the leading one.
        let trailing = format!("{item}\n\n");
        assert_eq!(
            removal_of(Language::Rust, &trailing, 0, 4),
            Some(plain.clone())
        );
        let leading = format!("\n{item}\n");
        assert_eq!(
            removal_of(Language::Rust, &leading, 0, 4),
            Some(plain.clone())
        );
        // Trailing spaces on the last line are not part of the key.
        let spaced = format!("{item}   \n");
        assert_eq!(removal_of(Language::Rust, &spaced, 0, 3), Some(plain));
        // A hunk of blank lines only is nothing.
        assert_eq!(
            removal_of(Language::Rust, "\n\n\nfn a() {\n}\n", 0, 3),
            None
        );
    }

    #[test]
    fn crlf_bytes_are_part_of_the_key() {
        let lf = "fn a() {\n    let x = 1;\n}\n";
        let crlf = "fn a() {\r\n    let x = 1;\r\n}\r\n";
        let r = whole_file(Language::Rust, Side::Removed, lf);
        let a = whole_file(Language::Rust, Side::Added, crlf);
        let (rc, ac) = (r.clone().unwrap(), a.clone().unwrap());
        assert_ne!(rc.key, ac.key);
        assert_eq!(pair_moves(&[r, a]), vec![]);
        // The trailing `\r\n` of the last line is trimmed, the inner one is kept.
        assert_eq!(ac.key, sha(b"fn a() {\r\n    let x = 1;\r\n}"));
        assert_eq!(ac.bytes, 27);
        // CRLF on both sides pairs.
        let b = whole_file(Language::Rust, Side::Removed, crlf);
        assert_eq!(pair_moves(&[b, Some(ac)]), vec![(0, 1)]);
        // A doc comment ends with its line ending: it is the first child here,
        // and a trailing line comment is the last.
        let doc = "/// Doc.\r\nfn d() {\r\n    1;\r\n}\r\n// tail\r\n";
        assert!(whole_file(Language::Rust, Side::Removed, doc).is_some());
        let doc_lf = "/// Doc.\nfn d() {\n    1;\n}\n/// tail\n";
        assert!(whole_file(Language::Rust, Side::Removed, doc_lf).is_some());
    }

    #[test]
    fn hostile_wide_file_is_bounded() {
        // 60,000 root children, two lines each, and every other one removed. A
        // side over 1 MiB is not parsed (R54), so this is about the widest file
        // of two-line items that can reach `candidate`.
        const N: usize = 60_000;
        let item = |i: usize| format!("fn f{i}() {{\n}}\n");
        let old: String = (0..N).map(item).collect();
        let new: String = (0..N).filter(|i| i % 2 == 0).map(item).collect();
        let mut p = Parsers::new();
        let (o, n) = (
            blob(&mut p, Language::Rust, &old),
            blob(&mut p, Language::Rust, &new),
        );
        assert!(old.len() <= crate::parse::MAX_PARSE_SIDE_BYTES);
        assert_eq!(o.facts.children.len(), N);
        // The hunks the line diff would give (item `i` is lines `2i` and `2i + 1`),
        // built by hand: the debug-build diff of 120,000 lines takes half a minute
        // and is not what this test is about.
        let hunks: Vec<LineHunk> = (0..N)
            .filter(|i| i % 2 == 1)
            .map(|i| LineHunk {
                old_start: 2 * i,
                old_len: 2,
                new_start: i,
                new_len: 0,
            })
            .collect();
        assert_eq!(hunks.len(), N / 2);
        let mut all = Vec::with_capacity(hunks.len());
        for h in &hunks {
            assert!(removed(h) && h.old_len == 2, "{h:?}");
            all.push(cand(Language::Rust, Side::Removed, &o, h));
        }
        assert!(all.iter().all(Option::is_some));
        // Every key is different: nothing to pair on removals only.
        assert_eq!(pair_moves(&all), vec![]);
        // One hunk deep in the file is found, and has the item's own key.
        let mid = &hunks[N / 4];
        let text = format!("fn f{}() {{\n}}", 2 * (N / 4) + 1);
        let got = cand(Language::Rust, Side::Removed, &o, mid)
            .unwrap_or_else(|| panic!("the middle hunk"));
        assert_eq!(got.key, sha(text.as_bytes()));
        // Added side: the same items inserted into another file (here `old` is
        // that file's new blob) pair up one for one.
        let adds: Vec<Option<Candidate>> = hunks
            .iter()
            .map(|h| {
                let ins = LineHunk {
                    old_start: 0,
                    old_len: 0,
                    new_start: h.old_start,
                    new_len: h.old_len,
                };
                cand(Language::Rust, Side::Added, &o, &ins)
            })
            .collect();
        assert_eq!(adds.len(), N / 2);
        assert!(adds.iter().all(Option::is_some));
        let both: Vec<Option<Candidate>> = all.into_iter().chain(adds).collect();
        let pairs = pair_moves(&both);
        assert_eq!(pairs.len(), N / 2);
        assert!(
            pairs
                .iter()
                .enumerate()
                .all(|(k, &(r, a))| r == k && a == k + N / 2)
        );
        // `n` is the file the removals leave; its children are every even item.
        assert_eq!(n.facts.children.len(), N / 2);
    }
}
