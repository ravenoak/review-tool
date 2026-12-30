//! Matching the clauses of two sides of a Markdown file (M3.2, Task 52; spike B).
//!
//! RED stub: `match_clauses` fails closed.

use super::clauses::Clause;
use super::markdown::MdDoc;

/// The most units of work for the matching of one file pair.
pub(crate) const MAX_FILE_PAIR_WORK: u64 = 64 << 20;

/// The most units of work for all file pairs of one model.
pub(crate) const MAX_MODEL_WORK: u64 = 256 << 20;

/// One side of a file pair, as `clauses_of` made it from `text`.
pub(crate) struct SideInput<'a> {
    pub clauses: &'a [Clause],
    pub text: &'a str,
    pub doc: &'a MdDoc,
}

/// Which pass made a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Via {
    SectionExact,
    BlockExact,
    Label,
    BlockSimilar,
}

/// Where a paired clause went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Relation {
    InPlace,
    Moved,
    Reordered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pair {
    pub base: usize,
    pub head: usize,
    pub via: Via,
    pub score_milli: u16,
    pub text_equal: bool,
    pub relation: Relation,
    pub ambiguous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Matching {
    pub pairs: Vec<Pair>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatchStop {
    Budget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Work {
    pub used: u64,
    pub limit: u64,
}

impl Work {
    pub(crate) fn new(limit: u64) -> Work {
        Work { used: 0, limit }
    }

    pub(crate) fn tick(&mut self, n: u64) -> Result<(), MatchStop> {
        let _ = n;
        Err(MatchStop::Budget)
    }

    pub(crate) fn pair(&self) -> Work {
        Work::new(0)
    }

    pub(crate) fn charge(&mut self, pair: &Work) -> Result<(), MatchStop> {
        let _ = pair;
        Err(MatchStop::Budget)
    }
}

pub(crate) fn match_clauses(
    base: &SideInput<'_>,
    head: &SideInput<'_>,
    work: &mut Work,
) -> Result<Matching, MatchStop> {
    let _ = (base, head, work);
    Err(MatchStop::Budget)
}

/// The distinct lower-cased words of a source text, as sorted hashes: at most
/// `SKETCH` of them, the smallest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tokens {
    pub set: Vec<u64>,
    pub sketched: bool,
}

pub(crate) fn tokens(source: &str) -> Tokens {
    let _ = source;
    Tokens {
        set: Vec::new(),
        sketched: false,
    }
}

/// The Dice score of two token sets in thousandths, and the steps it took.
pub(crate) fn dice_milli(a: &Tokens, b: &Tokens) -> (u16, u64) {
    let _ = (a, b);
    (0, 0)
}

/// Which elements of `seq` stay on the longest strictly increasing run.
pub(crate) fn lis_keep(seq: &[usize]) -> Vec<bool> {
    vec![false; seq.len()]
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

    /// A side made from Markdown text: the text, its blocks and its clauses.
    struct Parsed {
        text: String,
        doc: MdDoc,
        clauses: Clauses,
    }

    impl Parsed {
        fn input(&self) -> SideInput<'_> {
            SideInput {
                clauses: &self.clauses.items,
                text: &self.text,
                doc: &self.doc,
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
            doc,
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
        assert_eq!(
            got(&b, &h, &m),
            [
                same("# T", BlockExact, InPlace),
                same("Same.", BlockExact, InPlace),
                same("Same.", BlockExact, InPlace),
            ]
        );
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
            doc: &b.doc,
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
        let mut big = Work::new(u64::MAX);
        assert_eq!(big.tick(u64::MAX), Ok(()));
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

    // ---- many clauses: the work is linear ----------------------------------

    /// The bound on work: `C * n * (log2 n + 1)`, for `n` clauses on the larger
    /// side. `C` is the number measured in the tests that use it.
    const C: u64 = 64;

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
            doc: &b.doc,
        };
        let hi = SideInput {
            clauses: hc,
            text: &h.text,
            doc: &h.doc,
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
