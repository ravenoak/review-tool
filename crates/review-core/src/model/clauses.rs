//! Clauses of a Markdown side (M3.1, Task 49; spike B, question 1 and 5).
//!
//! `clauses_of` turns the blocks of `parse_markdown` into clauses: the unit that
//! later parts match, label and show. Nothing here copies a side: a clause holds a
//! byte range, a digest and a few small values.
//!
//! * **Which blocks.** Every block is a clause (heading, paragraph, table row,
//!   code block, HTML block, link definition, front matter), except the table
//!   delimiter row. It is a `TableRow` block that carries no text: it is the
//!   second row of a table and has the shape `|---|:-:|`. It is dropped. An
//!   alignment change is then no clause change, and a changed header row or a
//!   changed cell still is. List items, quotes and footnote definitions are
//!   containers listed on the clause, never clauses. A heading in a quote is a
//!   clause.
//! * **Text.** The text of a clause is its range, with the prefix of each later
//!   line removed (`> ` and the indent of a list item: quirk 2 of Task 48), then
//!   every run of white space made one space, trimmed, case kept. At most as
//!   many `>` are removed from a line as there are quotes around the block.
//!   `text_digest` is the SHA-256 of that text. A CRLF and an LF file give the
//!   same digest.
//! * **Heading chain.** The SHA-256 of the text of each enclosing heading, as
//!   above, outermost first. A heading is hashed once, however many clauses it
//!   encloses. `heading_text` is what a reader sees: the text of each heading
//!   through `escape_text` (I3), cut at 256 source bytes on a char boundary, with
//!   `cut` set. The digest is over the whole text.
//! * **Occurrence.** The k-th clause with the same chain and text digest in
//!   document order, from 0. Two equal paragraphs in one section differ by it.
//! * **Id.** `clause_id` hashes the domain, the path, the side, the chain, the
//!   text digest and the occurrence. No line, byte offset or kind enters it, so
//!   a clause keeps its id when it moves inside its section or when text above it
//!   changes. A heading chain that changes gives new ids for the section.
//! * **Bounds (I5), counters only.** At most `MAX_CLAUSES` clauses and
//!   `MAX_SENTENCES` sentences (counted over paragraphs, table rows and headings,
//!   which are the clauses of prose), and a sum of range lengths of at most 4
//!   times the text. The parser's leaf blocks do not overlap, so the sum is
//!   never over the text for a real parse: the cap holds a forged or later
//!   `MdDoc`. A range that is not a range of the text is the same stop, and
//!   so are more than 6 enclosing headings. Each stop is `ClauseStop::Budget`.
//!   The work is counted (`clauses_counted`) and a test bounds it.

use std::ops::Range;
use std::sync::Arc;

use super::graph::SpanSide;
use super::markdown::{BlockKind, Container, MdDoc};

/// The most clauses of one side.
pub(crate) const MAX_CLAUSES: usize = 20_000;

/// The most sentences of one side, over the paragraphs, table rows and headings.
pub(crate) const MAX_SENTENCES: usize = 50_000;

/// The most source bytes of a heading that `HeadingText` keeps.
pub(crate) const MAX_HEADING_BYTES: usize = 256;

/// The sum of the lengths of all ranges is at most this many times the text.
pub(crate) const RANGE_SUM_FACTOR: usize = 4;

/// What a reader sees of one enclosing heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeadingText {
    /// The heading text through `escape_text`, from at most 256 source bytes.
    /// Shared by every clause under the heading.
    pub text: Arc<str>,
    /// True when the source text was longer and was cut.
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Clause {
    /// The index of the block in `MdDoc::blocks`.
    pub block: usize,
    pub kind: BlockKind,
    pub containers: Vec<Container>,
    /// SHA-256 of the normalized text of each enclosing heading, outermost first.
    pub heading_chain: Vec<[u8; 32]>,
    pub heading_text: Vec<HeadingText>,
    /// SHA-256 of the normalized text of the clause.
    pub text_digest: [u8; 32],
    /// The k-th clause with the same chain and text digest, from 0.
    pub occurrence: u32,
    pub range: Range<usize>,
    /// 0-based first line and the number of lines of the block.
    pub lines: (u32, u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Clauses {
    /// In document order.
    pub items: Vec<Clause>,
}

/// Why a side has no clauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClauseStop {
    /// A cap of the module doc.
    Budget,
}

/// The clauses of `doc`, which `parse_markdown` made from `text`.
pub(crate) fn clauses_of(text: &str, doc: &MdDoc) -> Result<Clauses, ClauseStop> {
    clauses_counted(text, doc).0
}

/// `clauses_of` with the steps it took: a byte or a block, each time one is looked
/// at. A test bounds the count by the length of the text.
pub(crate) fn clauses_counted(_text: &str, _doc: &MdDoc) -> (Result<Clauses, ClauseStop>, u64) {
    (Err(ClauseStop::Budget), 0)
}

/// The id of a clause: lowercase hex SHA-256 over the domain `cla1`, the path
/// bytes, the side (`old` or `new`), the heading chain (the digests joined into
/// one part), the text digest and the occurrence (four bytes, little endian),
/// each part framed by its length as `u64` little-endian (ADR 0013).
pub(crate) fn clause_id(_path: &[u8], _side: SpanSide, _c: &Clause) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::super::markdown::{MAX_MARKDOWN_SIDE_BYTES, MdBlock, parse_markdown};
    use super::*;
    use crate::escape_text;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    fn cut(text: &str) -> Clauses {
        let doc = parse_markdown(text).expect("parses");
        clauses_of(text, &doc).expect("clauses")
    }

    fn id(c: &Clause) -> String {
        clause_id(b"docs/a.md", SpanSide::New, c)
    }

    fn ids(text: &str) -> Vec<String> {
        cut(text).items.iter().map(id).collect()
    }

    fn sha(s: &str) -> [u8; 32] {
        Sha256::digest(s.as_bytes()).into()
    }

    /// Kind, containers and text of each clause.
    fn seen(text: &str) -> Vec<(BlockKind, Vec<Container>, &str)> {
        cut(text)
            .items
            .into_iter()
            .map(|c| {
                (
                    c.kind,
                    c.containers,
                    text.get(c.range).expect("the range slices"),
                )
            })
            .collect()
    }

    fn kt(text: &str) -> Vec<(BlockKind, &str)> {
        seen(text).into_iter().map(|(k, _, t)| (k, t)).collect()
    }

    fn one(text: &str) -> Clause {
        let mut c = cut(text).items;
        assert_eq!(c.len(), 1, "{text:?}");
        c.remove(0)
    }

    use super::super::markdown::heavy;

    // ---- which blocks are clauses ------------------------------------------

    const MIXED: &str = concat!(
        "---\ntitle: x\n---\n\n",
        "# Top\n\n",
        "Para one.\n\n",
        "| a | b |\n|---|---|\n| 1 | 2 |\n\n",
        "- item one\n- item two\n  continued\n\n",
        "> quoted\n> # Heading in quote\n\n",
        "```\ncode\n```\n\n",
        "<div>html</div>\n\n",
        "[ref]: /x\n",
    );

    #[test]
    fn every_kind_of_block_is_a_clause_and_the_delimiter_row_is_not() {
        use BlockKind::*;
        use Container::*;
        assert_eq!(
            seen(MIXED),
            [
                (FrontMatter, vec![], "---\ntitle: x\n---"),
                (Heading, vec![], "# Top"),
                (Paragraph, vec![], "Para one."),
                (TableRow, vec![], "| a | b |"),
                (TableRow, vec![], "| 1 | 2 |"),
                (Paragraph, vec![ListItem], "item one"),
                (Paragraph, vec![ListItem], "item two\n  continued"),
                (Paragraph, vec![BlockQuote], "quoted"),
                (Heading, vec![BlockQuote], "# Heading in quote"),
                (CodeBlock, vec![], "```\ncode\n```"),
                (HtmlBlock, vec![], "<div>html</div>"),
                (LinkDefinition, vec![], "[ref]: /x"),
            ]
        );
        let doc = parse_markdown(MIXED).expect("parses");
        assert_eq!(doc.blocks.len(), 13, "the parser lists the delimiter row");
        assert_eq!(cut(MIXED).items.len(), 12);
    }

    #[test]
    fn a_clause_names_its_block() {
        let doc = parse_markdown(MIXED).expect("parses");
        let clauses = clauses_of(MIXED, &doc).expect("clauses");
        for c in &clauses.items {
            let b: &MdBlock = &doc.blocks[c.block];
            assert_eq!(
                (c.kind, &c.containers, &c.range),
                (b.kind, &b.containers, &b.range)
            );
        }
        let blocks: Vec<usize> = clauses.items.iter().map(|c| c.block).collect();
        assert!(blocks.windows(2).all(|w| w[0] < w[1]), "{blocks:?}");
        // The delimiter row, block 4, is the one that is skipped.
        assert!(!blocks.contains(&4), "{blocks:?}");
    }

    #[test]
    fn the_delimiter_row_is_dropped_only_where_it_is_one() {
        use BlockKind::TableRow;
        // Alignment colons, no leading pipe, and in a quote.
        assert_eq!(
            kt("| a | b |\n| :-- | --: |\n| 1 | 2 |"),
            [(TableRow, "| a | b |"), (TableRow, "| 1 | 2 |")]
        );
        assert_eq!(
            kt("a | b\n---|---\n1 | 2"),
            [(TableRow, "a | b"), (TableRow, "1 | 2")]
        );
        assert_eq!(
            kt("> | a |\n> |---|\n> | b |"),
            [(TableRow, "| a |"), (TableRow, "| b |")]
        );
        // Two tables, one after the other: each loses its own delimiter row.
        assert_eq!(
            kt("| a |\n|---|\n| 1 |\n\n| b |\n|---|\n| 2 |"),
            [
                (TableRow, "| a |"),
                (TableRow, "| 1 |"),
                (TableRow, "| b |"),
                (TableRow, "| 2 |")
            ]
        );
        // A body row that has the shape of a delimiter row is a row of text.
        assert_eq!(
            kt("| a | b |\n|---|---|\n| - | - |"),
            [(TableRow, "| a | b |"), (TableRow, "| - | - |")]
        );
        // A table of only a header and a delimiter has one clause.
        assert_eq!(kt("| a |\n|---|"), [(TableRow, "| a |")]);
    }

    #[test]
    fn a_list_item_is_a_container_with_its_own_text_only() {
        use BlockKind::Paragraph;
        use Container::ListItem;
        assert_eq!(
            seen("- a\n  - b\n- c\n"),
            [
                (Paragraph, vec![ListItem], "a"),
                (Paragraph, vec![ListItem, ListItem], "b"),
                (Paragraph, vec![ListItem], "c"),
            ]
        );
        // The outer item's clause stops where its list begins.
        assert_eq!(
            seen("1. outer\n   - inner\n"),
            [
                (Paragraph, vec![ListItem], "outer"),
                (Paragraph, vec![ListItem, ListItem], "inner"),
            ]
        );
        // An item with no text has no clause.
        assert!(cut("-\n-\n").items.is_empty());
    }

    #[test]
    fn a_quote_and_a_footnote_are_containers_too() {
        use BlockKind::Paragraph;
        use Container::*;
        assert_eq!(
            seen("> one\n>\n> - two\n\ntext[^1]\n\n[^1]: note\n"),
            [
                (Paragraph, vec![BlockQuote], "one"),
                (Paragraph, vec![BlockQuote, ListItem], "two"),
                (Paragraph, vec![], "text[^1]"),
                (Paragraph, vec![FootnoteDefinition], "note"),
            ]
        );
    }

    #[test]
    fn an_empty_side_has_no_clause() {
        assert!(cut("").items.is_empty());
        assert!(cut("\n\n  \n").items.is_empty());
    }

    #[test]
    fn lines_are_a_0_based_start_and_a_count() {
        let text = "# H\n\nline one\nline two\nline three\n\n| a |\n|---|\n| b |\n";
        let lines: Vec<(u32, u32)> = cut(text).items.iter().map(|c| c.lines).collect();
        // The delimiter row (line 7) is no clause, so `| b |` is on line 8.
        assert_eq!(lines, [(0, 1), (2, 3), (6, 1), (8, 1)]);
        // CRLF and a lone CR count as one line end each.
        let crlf = "a\r\nb\r\n\r\nc";
        let l: Vec<(u32, u32)> = cut(crlf).items.iter().map(|c| c.lines).collect();
        assert_eq!(l, [(0, 2), (3, 1)]);
        let cr = "a\rb\r\rc";
        let l: Vec<(u32, u32)> = cut(cr).items.iter().map(|c| c.lines).collect();
        assert_eq!(l, [(0, 2), (3, 1)]);
    }

    // ---- the text of a clause ----------------------------------------------

    #[test]
    fn the_digest_is_over_the_text_with_white_space_collapsed() {
        let c = one("  Some   text\n\twith  gaps.  ");
        assert_eq!(c.text_digest, sha("Some text with gaps."));
        // Case is kept, and so is every other character.
        assert_ne!(one("some text").text_digest, one("Some text").text_digest);
        assert_eq!(one("Some text").text_digest, sha("Some text"));
        // Line ends and tabs are white space; an NBSP too.
        assert_eq!(one("a\u{a0}b").text_digest, sha("a b"));
    }

    #[test]
    fn a_multi_line_text_loses_the_prefix_of_its_container() {
        let plain = one("one\ntwo\nthree").text_digest;
        assert_eq!(plain, sha("one two three"));
        let same = [
            "> one\n> two\n> three",
            ">one\n>two\n>three",
            "> one\ntwo\nthree",                // lazy continuation
            "> > one\n> > two\n> > three",      // two quotes
            "- a\n  - one\n    two\n    three", // a nested list: the last clause
            "- > one\n  > two\n  > three",      // a quote in a list
            "> - one\n>   two\n>   three",      // a list in a quote
            "1. x\n\n   > one\n   > two\n   > three",
        ];
        for text in same {
            let items = cut(text).items;
            let last = items.last().expect("a clause");
            assert_eq!(last.text_digest, plain, "{text:?}");
        }
    }

    #[test]
    fn a_greater_than_sign_that_is_text_stays() {
        // An escaped marker is text: the quote's own marker goes, this one stays.
        let c = one("> one\n> \\> two");
        assert_eq!(c.text_digest, sha("one \\> two"));
        // In a list item there is no quote to strip.
        let items = cut("- one\n  \\> two").items;
        assert_eq!(items[0].text_digest, sha("one \\> two"));
        // In a code block in a quote: the quote marker goes, the text `>` stays.
        let q = one("> ```\n> a\n> > b\n> ```");
        let plain = one("```\na\n> b\n```");
        assert_eq!(q.text_digest, plain.text_digest);
        assert_eq!(plain.text_digest, sha("``` a > b ```"));
    }

    #[test]
    fn crlf_and_lf_give_the_same_digests_and_ids() {
        let lf = "# Title\n\nPara one\nline two.\n\n- item\n  more\n\n> quote\n> more\n";
        let crlf = lf.replace('\n', "\r\n");
        let cr = lf.replace('\n', "\r");
        let (a, b, c) = (cut(lf), cut(&crlf), cut(&cr));
        assert_eq!(a.items.len(), 4);
        for other in [&b, &c] {
            let d =
                |x: &Clauses| -> Vec<[u8; 32]> { x.items.iter().map(|c| c.text_digest).collect() };
            assert_eq!(d(&a), d(other));
        }
        assert_eq!(ids(lf), ids(&crlf));
        assert_eq!(ids(lf), ids(&cr));
        // The ranges differ, as they should.
        assert_ne!(a.items[1].range, b.items[1].range);
    }

    // ---- ids ---------------------------------------------------------------

    #[test]
    fn an_id_is_64_lowercase_hex_digits() {
        for i in ids(MIXED) {
            assert_eq!(i.len(), 64, "{i}");
            assert!(
                i.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                "{i}"
            );
        }
    }

    #[test]
    fn the_id_layout_is_the_documented_one() {
        let c = cut("# A\n\nBody text.").items.remove(1);
        assert_eq!(c.heading_chain, [sha("A")]);
        let mut sha_all = Sha256::new();
        let chain: Vec<u8> = sha("A").to_vec();
        let occ = 0u32.to_le_bytes();
        let parts: [&[u8]; 6] = [
            b"cla1",
            b"docs/a.md",
            b"new",
            &chain,
            &sha("Body text."),
            &occ,
        ];
        for p in parts {
            sha_all.update((p.len() as u64).to_le_bytes());
            sha_all.update(p);
        }
        let want: String = sha_all
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(id(&c), want);
        // No heading: an empty chain part.
        let c = one("Body text.");
        let mut sha_all = Sha256::new();
        let parts: [&[u8]; 6] = [b"cla1", b"docs/a.md", b"new", b"", &sha("Body text."), &occ];
        for p in parts {
            sha_all.update((p.len() as u64).to_le_bytes());
            sha_all.update(p);
        }
        let want: String = sha_all
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(id(&c), want);
    }

    #[test]
    fn an_id_keeps_when_a_clause_moves_inside_its_section() {
        let a = ids("# H\n\nFirst rule.\n\nSecond rule.\n\nThird rule.");
        let b = ids("# H\n\nThird rule.\n\nFirst rule.\n\nSecond rule.");
        assert_eq!(a[1..], [b[2].clone(), b[3].clone(), b[1].clone()]);
        assert_eq!(a[0], b[0]);
    }

    #[test]
    fn an_id_keeps_when_text_above_it_changes() {
        let base = ids("# H\n\nFirst rule.\n\nSecond rule.");
        // A paragraph and a whole section added above: every byte offset and
        // every line number moves.
        let above = ids(
            "Intro text, new.\n\n## Other\n\nMore text.\n\nlots\nof\nlines\n\n# H\n\nFirst rule.\n\nSecond rule.",
        );
        assert_eq!(&above[above.len() - 3..], &base[..]);
        // An edit of the text above, in the same section, leaves the later ids.
        let edited = ids("# H\n\nFirst rule, reworded at length.\n\nSecond rule.");
        assert_eq!(edited[2], base[2]);
        assert_ne!(edited[1], base[1]);
    }

    #[test]
    fn an_id_changes_with_the_side_the_path_and_the_text() {
        let c = one("Some rule.");
        let new = clause_id(b"docs/a.md", SpanSide::New, &c);
        let old = clause_id(b"docs/a.md", SpanSide::Old, &c);
        assert_ne!(new, old);
        assert_ne!(new, clause_id(b"docs/b.md", SpanSide::New, &c));
        assert_ne!(new, clause_id(b"docs/a.md.", SpanSide::New, &c));
        assert_ne!(new, id(&one("Some rule")));
        assert_ne!(new, id(&one("some rule.")));
        // White space inside the text does not matter.
        assert_eq!(new, id(&one("Some  rule.\n")));
    }

    #[test]
    fn an_id_changes_with_the_heading_chain() {
        let a = ids("# A\n\nRule.");
        let b = ids("# B\n\nRule.");
        let none = ids("Rule.");
        assert_ne!(a[1], b[1]);
        assert_ne!(a[1], none[0]);
    }

    #[test]
    fn equal_clauses_get_occurrence_0_1_2_and_different_ids() {
        let c = cut("x\n\nx\n\nx\n\ny\n\nx");
        let occ: Vec<u32> = c.items.iter().map(|c| c.occurrence).collect();
        assert_eq!(occ, [0, 1, 2, 0, 3]);
        let set: BTreeSet<String> = c.items.iter().map(id).collect();
        assert_eq!(set.len(), 5);
        // Equal under white space.
        let c = cut("a  b\n\na b\n");
        assert_eq!(c.items[1].occurrence, 1);
        // The count restarts under another chain.
        let c = cut("# A\n\nx\n\nx\n\n# B\n\nx\n");
        let occ: Vec<u32> = c.items.iter().map(|c| c.occurrence).collect();
        assert_eq!(occ, [0, 0, 1, 0, 0]);
    }

    #[test]
    fn removing_one_of_equal_clauses_keeps_the_ids_of_the_first_ones() {
        let three = ids("x\n\nx\n\nx");
        let two = ids("x\n\nx");
        assert_eq!(three[..2], two[..]);
    }

    // ---- the heading chain -------------------------------------------------

    #[test]
    fn the_chain_is_the_digests_of_the_enclosing_headings_outermost_first() {
        let c = cut("# One\n\n## Two  words\n\nBody.\n\n## Next\n\nOther.\n").items;
        let (h1, h2, body, next, other) = (&c[0], &c[1], &c[2], &c[3], &c[4]);
        assert!(
            h1.heading_chain.is_empty(),
            "a heading's chain leaves out itself"
        );
        assert_eq!(h2.heading_chain, [sha("One")]);
        assert_eq!(body.heading_chain, [sha("One"), sha("Two words")]);
        assert_eq!(next.heading_chain, [sha("One")]);
        assert_eq!(other.heading_chain, [sha("One"), sha("Next")]);
    }

    #[test]
    fn the_chain_follows_the_levels() {
        // The same words, but the second heading moves up a level: the body is no
        // longer inside the first heading, so its id changes.
        let nested = cut("# A\n\n## B\n\nBody.").items;
        let flat = cut("# A\n\n# B\n\nBody.").items;
        assert_eq!(nested[2].heading_chain, [sha("A"), sha("B")]);
        assert_eq!(flat[2].heading_chain, [sha("B")]);
        assert_ne!(id(&nested[2]), id(&flat[2]));
        // A level that skips (`#` then `###`) is still one level down.
        let skip = cut("# A\n\n### B\n\nBody.").items;
        assert_eq!(skip[2].heading_chain, nested[2].heading_chain);
        // Headings of six levels fill the chain.
        let deep = cut("# 1\n## 2\n### 3\n#### 4\n##### 5\n###### 6\n\nBody.").items;
        assert_eq!(deep[6].heading_chain.len(), 6);
    }

    #[test]
    fn a_heading_in_a_quote_does_not_change_the_chain_after_it() {
        let c = cut("# A\n\n> ## Q\n\nBody.").items;
        assert_eq!(c[1].heading_chain, [sha("A")]);
        assert_eq!(c[2].heading_chain, [sha("A")]);
    }

    #[test]
    fn a_setext_heading_hashes_its_text_and_not_the_underline() {
        let c = cut("Title\n=====\n\nBody.").items;
        assert_eq!(c[1].heading_chain, [sha("Title")]);
        // The heading's own text keeps its underline: it is the clause's range.
        assert_eq!(c[0].text_digest, sha("Title ====="));
    }

    #[test]
    fn a_heading_is_hashed_with_its_markup() {
        let c = cut("# A *b*  `c`\n\nBody.").items;
        assert_eq!(c[1].heading_chain, [sha("A *b* `c`")]);
        assert_eq!(c[0].text_digest, sha("# A *b* `c`"));
    }

    // ---- heading text for display ------------------------------------------

    fn shown(text: &str) -> Vec<(String, bool)> {
        let c = cut(text).items;
        let last = c.last().expect("a clause");
        last.heading_text
            .iter()
            .map(|h| (h.text.to_string(), h.cut))
            .collect()
    }

    #[test]
    fn heading_text_is_what_the_heading_says() {
        assert_eq!(
            shown("# One\n\n## Two\n\nBody."),
            [("One".to_string(), false), ("Two".to_string(), false)]
        );
        assert!(shown("Body.").is_empty());
    }

    #[test]
    fn a_long_heading_is_cut_at_256_source_bytes_and_says_so() {
        let long = "a".repeat(300);
        let s = shown(&format!("# {long}\n\nBody."));
        assert_eq!(s, [("a".repeat(256), true)]);
        // Exactly 256 is not cut.
        let s = shown(&format!("# {}\n\nBody.", "a".repeat(256)));
        assert_eq!(s, [("a".repeat(256), false)]);
        // The flag is per heading.
        let s = shown(&format!("# {long}\n\n## short\n\nBody."));
        assert_eq!(s, [("a".repeat(256), true), ("short".to_string(), false)]);
    }

    #[test]
    fn a_multi_byte_character_is_not_split_by_the_cut() {
        // `a`, then 2-byte characters: byte 256 is inside one.
        let two = format!("a{}", "\u{e9}".repeat(200));
        let s = shown(&format!("# {two}\n\nBody."));
        assert_eq!(s, [(format!("a{}", "\u{e9}".repeat(127)), true)]);
        // 3-byte and 4-byte characters.
        for ch in ['\u{3042}', '\u{1f600}'] {
            let t: String = std::iter::repeat_n(ch, 200).collect();
            let s = shown(&format!("# {t}\n\nBody."));
            let (text, cut) = &s[0];
            assert!(*cut);
            assert!(
                text.len() <= 256 && text.len() > 256 - ch.len_utf8(),
                "{}",
                text.len()
            );
            assert!(text.chars().all(|c| c == ch));
        }
    }

    #[test]
    fn heading_text_is_escaped_never_raw() {
        let s = shown("# a\u{202e}b\u{1b}c\n\nBody.");
        assert_eq!(s, [("a\\u{202e}b\\x1bc".to_string(), false)]);
        for (t, _) in &s {
            assert!(!t.contains('\u{202e}') && !t.contains('\u{1b}'), "{t:?}");
        }
        // A backslash is escaped too, so two sources never look the same.
        assert_eq!(shown("# a\\\\b\n\nBody.")[0].0, "a\\\\\\\\b");
        // The cut is on the source: 256 escape bytes stay 256 escapes.
        let s = shown(&format!("# {}\n\nBody.", "\u{1b}".repeat(300)));
        assert_eq!(s[0].0, escape_text("\u{1b}".repeat(256).as_bytes()));
        assert!(s[0].1);
    }

    #[test]
    fn the_id_depends_on_the_whole_heading_and_not_on_the_cut() {
        let head = "a".repeat(300);
        let one = format!("# {head}x\n\nBody.");
        let two = format!("# {head}y\n\nBody.");
        let (a, b) = (cut(&one).items, cut(&two).items);
        // Same text shown, and the same flag...
        assert_eq!(a[1].heading_text, b[1].heading_text);
        assert!(a[1].heading_text[0].cut);
        // ...but different digests, so different ids, for the body and the heading.
        assert_ne!(a[1].heading_chain, b[1].heading_chain);
        assert_eq!(a[1].heading_chain[0], sha(&format!("{head}x")));
        assert_ne!(id(&a[1]), id(&b[1]));
        assert_ne!(id(&a[0]), id(&b[0]));
    }

    // ---- the caps ----------------------------------------------------------

    #[test]
    fn at_most_20000_clauses() {
        let ok = "a\n\n".repeat(MAX_CLAUSES);
        assert_eq!(cut(&ok).items.len(), MAX_CLAUSES);
        let over = "a\n\n".repeat(MAX_CLAUSES + 1);
        let doc = parse_markdown(&over).expect("parses");
        assert_eq!(clauses_of(&over, &doc), Err(ClauseStop::Budget));
    }

    #[test]
    fn a_dropped_delimiter_row_is_not_counted() {
        // 19,998 paragraphs and a table of a header, a delimiter and a row:
        // 20,001 blocks, 20,000 clauses.
        let text = format!("{}| a |\n|---|\n| b |\n", "x\n\n".repeat(MAX_CLAUSES - 2));
        let doc = parse_markdown(&text).expect("parses");
        assert_eq!(doc.blocks.len(), MAX_CLAUSES + 1);
        assert_eq!(
            clauses_of(&text, &doc).expect("clauses").items.len(),
            MAX_CLAUSES
        );
    }

    fn sentences_text(n: usize) -> String {
        "Go. ".repeat(n)
    }

    #[test]
    fn at_most_50000_sentences() {
        let ok = sentences_text(MAX_SENTENCES);
        assert_eq!(cut(&ok).items.len(), 1);
        let over = sentences_text(MAX_SENTENCES + 1);
        let doc = parse_markdown(&over).expect("parses");
        assert_eq!(clauses_of(&over, &doc), Err(ClauseStop::Budget));
        // Spread over clauses, the sentences add up.
        let part = sentences_text(MAX_SENTENCES / 10);
        let ten = [part.as_str(); 10].join("\n\n");
        assert_eq!(cut(&ten).items.len(), 10);
        let eleven = [part.as_str(); 10].join("\n\n") + "\n\nOne more.";
        let doc = parse_markdown(&eleven).expect("parses");
        assert_eq!(clauses_of(&eleven, &doc), Err(ClauseStop::Budget));
    }

    #[test]
    fn paragraphs_table_rows_and_headings_count_sentences_and_other_blocks_do_not() {
        let many = sentences_text(MAX_SENTENCES + 1);
        let counted = [
            ("paragraph", many.clone()),
            ("heading", format!("# {many}")),
            ("table row", format!("| h |\n|---|\n| {many} |")),
            ("quoted paragraph", format!("> {many}")),
            ("list item", format!("- {many}")),
        ];
        for (name, text) in &counted {
            let doc = parse_markdown(text).expect("parses");
            assert_eq!(clauses_of(text, &doc), Err(ClauseStop::Budget), "{name}");
        }
        let free = [
            ("code block", format!("```\n{many}\n```")),
            ("indented code", format!("    {many}")),
            ("html block", format!("<div>\n{many}\n</div>")),
            ("front matter", format!("---\nk: {many}\n---\n")),
        ];
        for (name, text) in &free {
            let doc = parse_markdown(text).expect("parses");
            let c = clauses_of(text, &doc);
            assert!(c.is_ok(), "{name}: {c:?}");
            assert_eq!(c.expect("ok").items.len(), 1, "{name}");
        }
    }

    /// A doc built by hand: the parser never gives overlapping blocks.
    fn forged(ranges: impl IntoIterator<Item = Range<usize>>) -> MdDoc {
        MdDoc {
            blocks: ranges
                .into_iter()
                .map(|r| MdBlock {
                    kind: BlockKind::Paragraph,
                    containers: vec![Container::BlockQuote],
                    heading_path: Vec::new(),
                    range: r,
                })
                .collect(),
            calls: 0,
            nodes: 0,
        }
    }

    #[test]
    fn ranges_that_repeat_text_past_four_times_the_text_are_over_budget() {
        // A nested quote that put its text in every level would be 5 times the text.
        let text = "x".repeat(100);
        let four = forged(vec![0..100; 4]);
        assert!(clauses_of(&text, &four).is_ok(), "4 times is the limit");
        let five = forged(vec![0..100; 5]);
        assert_eq!(clauses_of(&text, &five), Err(ClauseStop::Budget));
        // One byte over, from a single range of many bytes and a short one.
        let mut ranges = vec![0..100; 4];
        ranges.push(0..1);
        assert_eq!(clauses_of(&text, &forged(ranges)), Err(ClauseStop::Budget));
    }

    #[test]
    fn real_nested_quotes_and_lists_stay_under_the_range_sum() {
        for text in [
            "> ".repeat(2000) + "x\n",
            "- ".repeat(2000) + "x\n",
            "- > ".repeat(1000) + "x\n",
            format!("{}x\n\n{}y\n", "- ".repeat(500), " ".repeat(1000)),
        ] {
            let doc = parse_markdown(&text).expect("parses");
            let sum: usize = doc.blocks.iter().map(|b| b.range.len()).sum();
            assert!(sum <= RANGE_SUM_FACTOR * text.len());
            assert!(clauses_of(&text, &doc).is_ok());
        }
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)]
    fn a_forged_doc_is_budget_and_never_a_panic() {
        let text = "h\u{e9}llo world";
        // Past the end, inside a character, start after end.
        for r in [0..99, 2..3, 3..1, 0..2] {
            let doc = forged(std::iter::once(r.clone()));
            assert_eq!(clauses_of(text, &doc), Err(ClauseStop::Budget), "{r:?}");
        }
        // A heading range that is not a range, and a chain of 7.
        let mut doc = forged(std::iter::once(0..5));
        doc.blocks[0].heading_path = std::iter::once(0..99).collect();
        assert_eq!(clauses_of(text, &doc), Err(ClauseStop::Budget));
        doc.blocks[0].heading_path = vec![0..1; 7];
        assert_eq!(clauses_of(text, &doc), Err(ClauseStop::Budget));
        doc.blocks[0].heading_path = vec![0..1; 6];
        assert!(clauses_of(text, &doc).is_ok());
        // An empty range is a range.
        let doc = forged(std::iter::once(0..0));
        assert!(clauses_of(text, &doc).is_ok());
        // Blocks out of order or equal do not panic.
        let doc = forged([6..11, 0..5, 0..5]);
        assert_eq!(clauses_of(text, &doc).expect("clauses").items.len(), 3);
    }

    // ---- work, by counter --------------------------------------------------

    /// What a counted run did.
    struct Run {
        steps: u64,
        /// The sum of the lengths of the block ranges.
        sum: usize,
        blocks: usize,
        /// The number of clauses, or the stop.
        clauses: Result<usize, ClauseStop>,
    }

    fn work(text: &str) -> Run {
        let doc = parse_markdown(text).expect("parses");
        let (r, steps) = clauses_counted(text, &doc);
        Run {
            steps,
            sum: doc.blocks.iter().map(|b| b.range.len()).sum(),
            blocks: doc.blocks.len(),
            clauses: r.map(|c| c.items.len()),
        }
    }

    /// 12 steps for each byte of ranges and each heading byte, and 16 for each
    /// block, plus the line table of the text.
    fn bound(text: &str, r: &Run) -> u64 {
        12 * (r.sum as u64) + 16 * (r.blocks as u64) + 2 * (text.len() as u64) + 64
    }

    fn assert_linear(text: &str) -> Run {
        let r = work(text);
        let bound = bound(text, &r);
        assert!(
            r.steps <= bound,
            "{} steps for {} bytes (bound {bound})",
            r.steps,
            text.len()
        );
        // A count that stays 0 proves nothing: each byte of a range is looked at.
        assert!(
            r.steps >= r.sum as u64,
            "{} steps for {} bytes",
            r.steps,
            r.sum
        );
        r
    }

    #[test]
    fn the_work_is_linear_on_20000_short_paragraphs_in_512_kib() {
        let _heavy = heavy();
        let unit = "abcdefghijklmnopqrstuvw.\n\n";
        let text = unit.repeat(MAX_CLAUSES);
        assert!(text.len() <= MAX_MARKDOWN_SIDE_BYTES);
        let full = assert_linear(&text);
        assert_eq!(full.clauses, Ok(MAX_CLAUSES));
        // And half as many take about half the steps.
        let half = assert_linear(&unit.repeat(MAX_CLAUSES / 2));
        assert!(full.steps <= 2 * half.steps + 64 && full.steps > half.steps);
    }

    #[test]
    fn the_work_is_linear_on_one_512_kib_paragraph() {
        let _heavy = heavy();
        let n = MAX_MARKDOWN_SIDE_BYTES;
        for text in [
            "word ".repeat(n / 5),
            "Some words here, then. ".repeat(22_700),
            "`".repeat(n / 2) + &"a ".repeat(n / 4),
            "word\n".repeat(n / 5),
        ] {
            assert!(text.len() <= n);
            let r = assert_linear(&text);
            assert_eq!(r.clauses, Ok(1), "{}", &text[..20]);
        }
        let small = assert_linear(&"word ".repeat(n / 10));
        let big = assert_linear(&"word ".repeat(n / 5));
        assert!(big.steps <= 2 * small.steps + 64 && big.steps > small.steps);
    }

    #[test]
    fn the_work_is_linear_when_every_clause_has_six_long_headings() {
        let _heavy = heavy();
        // Six headings of 70,000 bytes each, then 15,000 paragraphs under all
        // six. A heading hashed once for each clause would take 6.3 billion steps.
        let mut text = String::new();
        for level in 1..=6 {
            text.push_str(&format!("{} {}\n\n", "#".repeat(level), "h".repeat(70_000)));
        }
        text.push_str(&"p\n\n".repeat(15_000));
        assert!(text.len() <= MAX_MARKDOWN_SIDE_BYTES);
        assert_eq!(assert_linear(&text).clauses, Ok(6 + 15_000));
    }

    #[test]
    fn the_work_is_linear_on_deep_nesting_and_backticks() {
        let _heavy = heavy();
        let n = MAX_MARKDOWN_SIDE_BYTES;
        // Backtick runs of every length once: a scan to the end for each run
        // would take 1,000 times the length.
        let mut distinct = String::new();
        let mut k = 1;
        while distinct.len() < n - 1000 {
            distinct.push_str(&"`".repeat(k));
            distinct.push(' ');
            k += 1;
        }
        for text in [
            "> ".repeat(30_000) + "x\n",
            "- > ".repeat(30_000) + "x\n",
            distinct,
            "> a\n".repeat(n / 4),
            "- a\n  b\n".repeat(15_000),
        ] {
            assert!(assert_linear(&text).clauses.is_ok());
        }
    }

    // ---- deterministic, and the repo's own documents -----------------------

    #[test]
    fn two_runs_give_equal_output() {
        let _heavy = heavy();
        let spec = std::fs::read_to_string(repo_root().join(SPEC)).expect("reads the spec");
        let a = cut(&spec);
        let b = cut(&spec);
        assert_eq!(a, b);
        assert_eq!(
            a.items.iter().map(id).collect::<Vec<_>>(),
            b.items.iter().map(id).collect::<Vec<_>>()
        );
        assert_eq!(cut(MIXED), cut(MIXED));
    }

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

    #[test]
    fn the_repos_own_documents_give_clauses_with_unique_ids() {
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
        let mut total = 0;
        let mut with_duplicates = 0;
        for p in &files {
            let text = std::fs::read_to_string(p).expect("reads UTF-8");
            let Ok(doc) = parse_markdown(&text) else {
                assert!(text.len() > MAX_MARKDOWN_SIDE_BYTES, "{p:?}");
                continue;
            };
            let clauses = clauses_of(&text, &doc).unwrap_or_else(|e| panic!("{p:?}: {e:?}"));
            let line_count = u32::try_from(text.lines().count().max(1)).expect("fits");
            let mut seen = BTreeSet::new();
            for c in &clauses.items {
                assert!(seen.insert(id(c)), "{p:?}: two clauses with id {}", id(c));
                assert!(
                    text.get(c.range.clone()).is_some_and(|s| !s.is_empty()),
                    "{p:?}"
                );
                assert!(
                    c.lines.1 >= 1 && c.lines.0 + c.lines.1 <= line_count + 1,
                    "{p:?}: {:?}",
                    c.lines
                );
                assert!(
                    c.heading_chain.len() <= 6 && c.heading_chain.len() == c.heading_text.len()
                );
                if c.occurrence > 0 {
                    with_duplicates += 1;
                }
            }
            total += clauses.items.len();
        }
        assert!(total > 1000, "only {total} clauses");
        // Repeated lines exist in real documents, so the occurrence is used.
        assert!(with_duplicates > 0);
    }
}
