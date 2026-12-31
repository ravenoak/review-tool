//! The lexicon of modal words (M3.3, Task 55; spike C, Q1; ADR 0032).
//!
//! `docs/lexicon.md` is the owner's reference for the table and the rules below.
//!
//! `mask` blanks the bytes that carry no wording: code spans, link destinations,
//! bare URLs, inline HTML tags and autolinks. A blank byte is 0x01, so the text
//! keeps its length and every byte offset stays valid. `find_modals` finds the
//! modal words of the masked text, as byte ranges into the original.
//!
//! Both are linear and never recurse. The mask is one pass: each byte is read
//! once, a link or tag search continues from where the last one ended, and a
//! search that ran to the end of the text without a closer is not made again.
//! That is exact for a tag, whose search does not nest. It is a known gap for a
//! link destination, whose search tracks the depth of parentheses: a later
//! opener could close where the failed search could not, and is not masked
//! (#185). `work` counts the steps.
//! No input makes either function panic: every index is read with `get`.

use std::ops::Range;

use super::sentences::code_span_ranges;

/// Whether a word obliges (`Pos`) or forbids (`Neg`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Polarity {
    Pos,
    Neg,
}

/// The force of a modal word: how strongly it binds. A bigger number binds more.
pub(crate) type Force = u8;
pub(crate) const MANDATORY: Force = 3;
pub(crate) const RECOMMENDED: Force = 2;
pub(crate) const PERMITTED: Force = 1;

/// One row of the table. `text` is the word as written in `docs/lexicon.md`:
/// upper case when `caps_only`, lower case otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) id: &'static str,
    pub(crate) text: &'static str,
    pub(crate) caps_only: bool,
    pub(crate) polarity: Polarity,
    pub(crate) force: Force,
    pub(crate) confidence_milli: u16,
    pub(crate) caps_confidence_milli: u16,
}

const fn entry(
    id: &'static str,
    text: &'static str,
    caps_only: bool,
    polarity: Polarity,
    force: Force,
    confidence_milli: u16,
    caps_confidence_milli: u16,
) -> Entry {
    Entry {
        id,
        text,
        caps_only,
        polarity,
        force,
        confidence_milli,
        caps_confidence_milli,
    }
}

use Polarity::{Neg, Pos};

/// The table, in priority order: of two matches of the same length, the earlier
/// entry wins.
pub(crate) const ENTRIES: &[Entry] = &[
    entry(
        "caps.must_not",
        "MUST NOT",
        true,
        Neg,
        MANDATORY,
        1000,
        1000,
    ),
    entry(
        "caps.shall_not",
        "SHALL NOT",
        true,
        Neg,
        MANDATORY,
        1000,
        1000,
    ),
    entry("caps.must", "MUST", true, Pos, MANDATORY, 1000, 1000),
    entry("caps.shall", "SHALL", true, Pos, MANDATORY, 1000, 1000),
    entry("caps.required", "REQUIRED", true, Pos, MANDATORY, 600, 600),
    entry(
        "caps.should_not",
        "SHOULD NOT",
        true,
        Neg,
        RECOMMENDED,
        1000,
        1000,
    ),
    entry(
        "caps.not_recommended",
        "NOT RECOMMENDED",
        true,
        Neg,
        RECOMMENDED,
        1000,
        1000,
    ),
    entry("caps.should", "SHOULD", true, Pos, RECOMMENDED, 1000, 1000),
    entry(
        "caps.recommended",
        "RECOMMENDED",
        true,
        Pos,
        RECOMMENDED,
        800,
        800,
    ),
    entry("caps.may", "MAY", true, Pos, PERMITTED, 1000, 1000),
    entry("caps.optional", "OPTIONAL", true, Pos, PERMITTED, 600, 600),
    entry("lc.shall_not", "shall not", false, Neg, MANDATORY, 900, 900),
    entry("lc.shall", "shall", false, Pos, MANDATORY, 900, 900),
    entry("lc.never", "never", false, Neg, MANDATORY, 800, 950),
    entry("lc.do_not", "do not", false, Neg, MANDATORY, 800, 800),
    entry("lc.dont", "don't", false, Neg, MANDATORY, 800, 800),
    entry("lc.always", "always", false, Pos, MANDATORY, 700, 950),
    entry("lc.must_not", "must not", false, Neg, MANDATORY, 600, 600),
    entry("lc.mustnt", "mustn't", false, Neg, MANDATORY, 600, 600),
    entry("lc.must", "must", false, Pos, MANDATORY, 600, 600),
    entry(
        "ext.should_not",
        "should not",
        false,
        Neg,
        RECOMMENDED,
        500,
        500,
    ),
    entry(
        "ext.shouldnt",
        "shouldn't",
        false,
        Neg,
        RECOMMENDED,
        500,
        500,
    ),
    entry("ext.should", "should", false, Pos, RECOMMENDED, 500, 500),
];

/// Words that start a condition on a rule (`G-SCOPE-COND`).
pub(crate) const CONDITION_WORDS: &[&str] = &[
    "if",
    "when",
    "whenever",
    "unless",
    "except",
    "only",
    "otherwise",
    "provided",
    "until",
    "without",
];

/// Words that set how much a rule covers (`G-SCOPE-QUANT`).
pub(crate) const QUANTIFIER_WORDS: &[&str] = &[
    "all", "any", "each", "every", "some", "no", "none", "both", "either", "neither",
];

/// Bump when a row, a scope list, a mask rule or a matching rule changes. The
/// hash below covers the rows and the two lists only, so a change to a rule
/// needs this bump by hand.
pub(crate) const LEXICON_VERSION: u32 = 2;

/// SHA-256 (lower-case hex) of the canonical text of the table (see the test
/// `the_hash_is_the_hash_of_the_table`).
pub(crate) const LEXICON_HASH: &str =
    "8ee1d0ce30aff36bf7909c5a0d8b40f3bd9a3f18d19603731a90c98baab2fa98";

/// A modal word found in a text: its byte range, the index of its entry in
/// `ENTRIES` and its confidence (the entry's, or the ALL CAPS value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) range: Range<usize>,
    pub(crate) entry: usize,
    pub(crate) confidence_milli: u16,
}

/// The byte that stands for a masked byte.
const MASKED: u8 = 0x01;

/// A copy of `text` in which the bytes that carry no wording are 0x01: code
/// spans, link destinations (from `](` to the matching `)`), bare URLs
/// (`http://`, `https://`, `ftp://`, to white space) and inline HTML tags and
/// autolinks (`<` and an ASCII letter, `/`, `!` or `?`, to `>`). An opener with no
/// closer masks nothing.
pub(crate) fn mask(text: &str, work: &mut u64) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    if bytes.is_empty() {
        return out;
    }
    let spans = code_span_ranges(bytes, work);
    let mut span = 0;
    // A search that ran to the end of the text with no closer is not made again.
    let mut link_dead = false;
    let mut tag_dead = false;
    let mut i = 0;
    while i < bytes.len() {
        *work += 1;
        while spans.get(span).is_some_and(|s| s.end <= i) {
            span += 1;
        }
        if let Some(end) = spans.get(span).filter(|s| s.start <= i).map(|s| s.end) {
            *work += blank(&mut out, i..end);
            i = end;
            continue;
        }
        let next = bytes.get(i + 1).copied();
        let end = match bytes.get(i).copied() {
            Some(b']') if next == Some(b'(') && !link_dead => {
                let end = close_paren(bytes, i + 2, work);
                link_dead = end.is_none();
                end
            }
            Some(b'<')
                if !tag_dead
                    && next.is_some_and(|c| {
                        c.is_ascii_alphabetic() || matches!(c, b'/' | b'!' | b'?')
                    }) =>
            {
                let end = find_gt(bytes, i + 1, work);
                tag_dead = end.is_none();
                end
            }
            Some(b'h' | b'H' | b'f' | b'F') => url_end(bytes, i, work),
            _ => None,
        };
        match end {
            Some(end) => {
                *work += blank(&mut out, i..end);
                i = end;
            }
            None => i += 1,
        }
    }
    out
}

/// Blank `range` (clamped to `out`). Returns the number of bytes written.
fn blank(out: &mut [u8], range: Range<usize>) -> u64 {
    match out.get_mut(range) {
        Some(zone) => {
            zone.fill(MASKED);
            zone.len() as u64
        }
        None => 0,
    }
}

/// The end (exclusive) of the destination that opens at `from`, the byte after
/// `](`: the matching `)`, with nesting. `None` when the text ends first.
fn close_paren(bytes: &[u8], from: usize, work: &mut u64) -> Option<usize> {
    let mut depth = 1usize;
    for (k, &c) in bytes.get(from..)?.iter().enumerate() {
        *work += 1;
        match c {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(from + k + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// The end (exclusive) of the tag whose body starts at `from`: just after the
/// next `>`. `None` when the text ends first.
fn find_gt(bytes: &[u8], from: usize, work: &mut u64) -> Option<usize> {
    let rest = bytes.get(from..)?;
    match rest.iter().position(|&c| c == b'>') {
        Some(k) => {
            *work += k as u64 + 1;
            Some(from + k + 1)
        }
        None => {
            *work += rest.len() as u64;
            None
        }
    }
}

/// The end (exclusive) of a bare URL that starts at `at`: the next ASCII white
/// space, or the end of the text. `None` when no scheme starts at `at`.
fn url_end(bytes: &[u8], at: usize, work: &mut u64) -> Option<usize> {
    let rest = bytes.get(at..)?;
    let scheme = [&b"http://"[..], b"https://", b"ftp://"]
        .into_iter()
        .find(|s| {
            rest.get(..s.len())
                .is_some_and(|r| r.eq_ignore_ascii_case(s))
        })?;
    let body = rest.get(scheme.len()..)?;
    let k = body
        .iter()
        .position(u8::is_ascii_whitespace)
        .unwrap_or(body.len());
    *work += k as u64;
    Some(at + scheme.len() + k)
}

/// The id of the entry that needs the month and `MAY NOT` checks.
const MAY: &str = "caps.may";

/// A byte that is part of a word: a match must not touch one.
pub(crate) fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')
}

/// The most units in the gap between the two words of a form.
const MAX_GAP_UNITS: u8 = 3;

/// The end of the gap that starts at `from`, the place where the second word of
/// a form starts, or `None` when the bytes there are no gap. A unit is one space,
/// tab, `*` or `_`, or one line break (`\n`, `\r\n` or a lone `\r`) together with
/// the prefix of its container that follows it: any run of spaces, tabs and `>`.
/// A gap has one to three units, at most one line break, and does not start with
/// `_`, which is a word byte. It ends at the first byte that is none of these, so
/// the scan reads only the bytes of the gap, and the gaps of two forms do not
/// overlap. Each byte read is a step of `work`.
fn gap_end(b: &[u8], from: usize, work: &mut u64) -> Option<usize> {
    if b.get(from) == Some(&b'_') {
        return None;
    }
    let (mut at, mut units, mut broke) = (from, 0u8, false);
    loop {
        let width = match b.get(at) {
            Some(b' ' | b'\t' | b'*' | b'_') => {
                at += 1;
                units += 1;
                *work += 1;
                if units > MAX_GAP_UNITS {
                    return None;
                }
                continue;
            }
            Some(b'\n') => 1,
            Some(b'\r') if b.get(at + 1) == Some(&b'\n') => 2,
            Some(b'\r') => 1,
            _ => break,
        };
        // A second line break ends a paragraph, and no form crosses it.
        if broke {
            return None;
        }
        broke = true;
        at += width;
        *work += width as u64;
        while matches!(b.get(at), Some(b' ' | b'\t' | b'>')) {
            at += 1;
            *work += 1;
        }
        units += 1;
        if units > MAX_GAP_UNITS {
            return None;
        }
    }
    (units > 0).then_some(at)
}

/// The modal words of `text`, in byte order, as ranges into `text`. The words are
/// read in the masked text (see `mask`). A match is a whole word: no ASCII
/// letter, digit, `_` or `-` touches it. Of the entries that match at one place
/// the longest wins, and the earlier one in `ENTRIES` on a tie, so `MUST NOT` is
/// one match and `MUST` reads as the capital entry. The upper-case tier matches
/// only its own upper-case text and the other tier ignores ASCII case. `MAY` as a
/// month, `MAY NOT`, and a modal that is the whole quoted token match nothing.
pub(crate) fn find_modals(text: &str, work: &mut u64) -> Vec<Found> {
    find_modals_in(&mask(text, work), work)
}

/// `find_modals` on a text that `mask` has already blanked, so a caller that
/// needs the mask too masks once. The result is ranges into the masked text,
/// which has the length of the original.
pub(crate) fn find_modals_in(b: &[u8], work: &mut u64) -> Vec<Found> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < b.len() {
        *work += 1;
        let starts_word = b.get(i).is_some_and(u8::is_ascii_alphabetic)
            && (i == 0 || !b.get(i - 1).copied().is_some_and(is_word));
        if !starts_word {
            i += 1;
            continue;
        }
        *work += ENTRIES.len() as u64;
        let mut best: Option<(usize, usize)> = None;
        for (index, e) in ENTRIES.iter().enumerate() {
            if let Some(end) = match_entry(b, i, e, work)
                && best.is_none_or(|(_, longest)| end > longest)
            {
                best = Some((index, end));
            }
        }
        let Some((index, end)) = best else {
            i += 1;
            continue;
        };
        let Some(e) = ENTRIES.get(index) else {
            i += 1;
            continue;
        };
        let skipped = (e.id == MAY && (is_month(b, end, work) || is_may_not(b, end, work)))
            || is_quoted(b, i, end);
        if !skipped {
            let all_caps = b
                .get(i..end)
                .is_some_and(|w| !w.iter().any(u8::is_ascii_lowercase));
            found.push(Found {
                range: i..end,
                entry: index,
                confidence_milli: if all_caps {
                    e.caps_confidence_milli
                } else {
                    e.confidence_milli
                },
            });
        }
        i = end;
    }
    found
}

/// The end of `e` at `at`, if the whole entry (one word or two) matches there
/// and no word byte follows. The two words of a form are joined by a gap
/// (`gap_end`). The verifier reads a modal word of a model by the same function
/// (`graph_wording`).
pub(crate) fn match_entry(b: &[u8], at: usize, e: &Entry, work: &mut u64) -> Option<usize> {
    let mut words = e.text.split(' ');
    let mut pos = match_word(b, at, words.next()?, e.caps_only)?;
    if let Some(second) = words.next() {
        pos = match_word(b, gap_end(b, pos, work)?, second, e.caps_only)?;
    }
    if b.get(pos).copied().is_some_and(is_word) {
        return None;
    }
    Some(pos)
}

/// The end of `word` at `at`. An apostrophe in `word` is an ASCII apostrophe or
/// U+2019 in the text.
fn match_word(b: &[u8], at: usize, word: &str, caps_only: bool) -> Option<usize> {
    let mut pos = at;
    for &p in word.as_bytes() {
        if p == b'\'' {
            if b.get(pos) == Some(&b'\'') {
                pos += 1;
            } else if b.get(pos..pos + 3) == Some(&[0xE2, 0x80, 0x99][..]) {
                pos += 3;
            } else {
                return None;
            }
            continue;
        }
        let c = *b.get(pos)?;
        if (caps_only && c != p) || !c.eq_ignore_ascii_case(&p) {
            return None;
        }
        pos += 1;
    }
    Some(pos)
}

/// Is the text after `MAY` (which ends at `end`) a year of four digits, or a day
/// with an ordinal suffix? Then `MAY` is a month.
fn is_month(b: &[u8], end: usize, work: &mut u64) -> bool {
    let rest = b.get(end..).unwrap_or_default();
    let spaces = rest.iter().take_while(|&&c| c == b' ').count();
    let after = rest.get(spaces..).unwrap_or_default();
    let digits = after.iter().take_while(|c| c.is_ascii_digit()).count();
    *work += (spaces + digits) as u64;
    if digits == 4 {
        return true;
    }
    let suffix = after.get(digits..digits + 2).unwrap_or_default();
    let ordinal = [&b"st"[..], b"nd", b"rd", b"th"]
        .iter()
        .any(|s| suffix.eq_ignore_ascii_case(s));
    let ends = !after
        .get(digits + 2)
        .copied()
        .is_some_and(|c| c.is_ascii_alphanumeric());
    digits > 0 && ordinal && ends
}

/// Is the text after `MAY` (which ends at `end`) a gap and the word `NOT`?
fn is_may_not(b: &[u8], end: usize, work: &mut u64) -> bool {
    let Some(next) = gap_end(b, end, work) else {
        return false;
    };
    let rest = b.get(next..).unwrap_or_default();
    let word = rest.get(..3).unwrap_or_default();
    word.eq_ignore_ascii_case(b"not") && !rest.get(3).copied().is_some_and(is_word)
}

/// Is the match at `start..end` the whole quoted token: a quote before, a quote
/// after? A quote is `"` or, before, U+201C and, after, U+201D.
fn is_quoted(b: &[u8], start: usize, end: usize) -> bool {
    const OPEN: [u8; 3] = [0xE2, 0x80, 0x9C];
    const CLOSE: [u8; 3] = [0xE2, 0x80, 0x9D];
    let before = b.get(..start).unwrap_or_default();
    let after = b.get(end..).unwrap_or_default();
    (before.ends_with(b"\"") || before.ends_with(&OPEN))
        && (after.starts_with(b"\"") || after.starts_with(&CLOSE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    const DOC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/lexicon.md");

    fn doc() -> String {
        std::fs::read_to_string(DOC).expect("docs/lexicon.md exists")
    }

    /// The hits of `text` as (matched text, entry id, confidence), after checking
    /// that the ranges are in order, do not overlap and sit on char boundaries.
    fn hits(text: &str) -> Vec<(String, &'static str, u16)> {
        let found = find_modals(text, &mut 0);
        let mut at = 0;
        let mut out = Vec::new();
        for f in found {
            assert!(f.range.start >= at, "overlap or disorder in {text:?}");
            assert!(f.range.start < f.range.end, "empty range in {text:?}");
            assert!(text.is_char_boundary(f.range.start), "{text:?}");
            assert!(text.is_char_boundary(f.range.end), "{text:?}");
            at = f.range.end;
            let slice = text.get(f.range.clone()).expect("a char range");
            out.push((slice.to_owned(), ENTRIES[f.entry].id, f.confidence_milli));
        }
        out
    }

    fn one(text: &str, slice: &str, id: &str, confidence: u16) {
        let got = hits(text);
        assert_eq!(
            got,
            vec![(slice.to_owned(), entry_id(id), confidence)],
            "{text:?}"
        );
    }

    /// The `'static` id for `id` (so a test can build a hit by hand).
    fn entry_id(id: &str) -> &'static str {
        ENTRIES
            .iter()
            .find(|e| e.id == id)
            .unwrap_or_else(|| panic!("no entry {id}"))
            .id
    }

    fn none(text: &str) {
        assert_eq!(hits(text), vec![], "{text:?}");
    }

    fn ids(text: &str) -> Vec<&'static str> {
        hits(text).into_iter().map(|h| h.1).collect()
    }

    fn slices(text: &str) -> Vec<String> {
        hits(text).into_iter().map(|h| h.0).collect()
    }

    fn force_name(f: Force) -> &'static str {
        match f {
            MANDATORY => "mandatory",
            RECOMMENDED => "recommended",
            PERMITTED => "permitted",
            _ => "none",
        }
    }

    // --- the table --------------------------------------------------------

    /// The table of spike C, written out again as a literal, so that a change in
    /// `ENTRIES` is a change in two places.
    #[allow(clippy::type_complexity)]
    const SPIKE: &[(&str, &str, bool, Polarity, Force, u16, u16)] = &[
        ("caps.must_not", "MUST NOT", true, Neg, 3, 1000, 1000),
        ("caps.shall_not", "SHALL NOT", true, Neg, 3, 1000, 1000),
        ("caps.must", "MUST", true, Pos, 3, 1000, 1000),
        ("caps.shall", "SHALL", true, Pos, 3, 1000, 1000),
        ("caps.required", "REQUIRED", true, Pos, 3, 600, 600),
        ("caps.should_not", "SHOULD NOT", true, Neg, 2, 1000, 1000),
        (
            "caps.not_recommended",
            "NOT RECOMMENDED",
            true,
            Neg,
            2,
            1000,
            1000,
        ),
        ("caps.should", "SHOULD", true, Pos, 2, 1000, 1000),
        ("caps.recommended", "RECOMMENDED", true, Pos, 2, 800, 800),
        ("caps.may", "MAY", true, Pos, 1, 1000, 1000),
        ("caps.optional", "OPTIONAL", true, Pos, 1, 600, 600),
        ("lc.shall_not", "shall not", false, Neg, 3, 900, 900),
        ("lc.shall", "shall", false, Pos, 3, 900, 900),
        ("lc.never", "never", false, Neg, 3, 800, 950),
        ("lc.do_not", "do not", false, Neg, 3, 800, 800),
        ("lc.dont", "don't", false, Neg, 3, 800, 800),
        ("lc.always", "always", false, Pos, 3, 700, 950),
        ("lc.must_not", "must not", false, Neg, 3, 600, 600),
        ("lc.mustnt", "mustn't", false, Neg, 3, 600, 600),
        ("lc.must", "must", false, Pos, 3, 600, 600),
        ("ext.should_not", "should not", false, Neg, 2, 500, 500),
        ("ext.shouldnt", "shouldn't", false, Neg, 2, 500, 500),
        ("ext.should", "should", false, Pos, 2, 500, 500),
    ];

    #[test]
    fn the_table_is_the_table_of_spike_c() {
        assert_eq!(ENTRIES.len(), SPIKE.len());
        for (e, s) in ENTRIES.iter().zip(SPIKE) {
            let got = (
                e.id,
                e.text,
                e.caps_only,
                e.polarity,
                e.force,
                e.confidence_milli,
                e.caps_confidence_milli,
            );
            assert_eq!(got, *s, "{}", s.0);
        }
    }

    #[test]
    fn the_force_order_is_mandatory_then_recommended_then_permitted() {
        assert_eq!((MANDATORY, RECOMMENDED, PERMITTED), (3, 2, 1));
    }

    #[test]
    fn the_scope_lists_are_those_of_spike_c() {
        assert_eq!(
            CONDITION_WORDS.join(" "),
            "if when whenever unless except only otherwise provided until without"
        );
        assert_eq!(
            QUANTIFIER_WORDS.join(" "),
            "all any each every some no none both either neither"
        );
        assert_eq!(LEXICON_VERSION, 2);
    }

    fn canonical() -> String {
        let mut lines: Vec<String> = ENTRIES
            .iter()
            .map(|e| {
                format!(
                    "{}|{}|{}|{}|{}|{}|{}",
                    e.id,
                    e.text,
                    if e.caps_only { "caps" } else { "any" },
                    if e.polarity == Pos { "pos" } else { "neg" },
                    force_name(e.force),
                    e.confidence_milli,
                    e.caps_confidence_milli
                )
            })
            .collect();
        lines.push(format!("condition|{}", CONDITION_WORDS.join(" ")));
        lines.push(format!("quantifier|{}", QUANTIFIER_WORDS.join(" ")));
        lines.join("\n")
    }

    #[test]
    fn the_hash_is_the_hash_of_the_table() {
        let digest = Sha256::digest(canonical().as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            LEXICON_HASH, hex,
            "the table changed: update LEXICON_HASH and bump LEXICON_VERSION"
        );
    }

    // --- the doc ----------------------------------------------------------

    fn between(doc: &str, name: &str) -> String {
        let start = format!("<!-- lexicon:{name}:start -->");
        let end = format!("<!-- lexicon:{name}:end -->");
        let from = doc.find(&start).expect("a start marker") + start.len();
        let to = doc.find(&end).expect("an end marker");
        assert!(from <= to, "markers in order");
        doc.get(from..to).expect("between the markers").to_owned()
    }

    fn cell(c: &str) -> String {
        c.trim().trim_matches('`').to_owned()
    }

    #[test]
    fn the_doc_table_equals_the_code_table() {
        let doc = doc();
        let table = between(&doc, "table");
        let rows: Vec<Vec<String>> = table
            .lines()
            .filter(|l| l.trim_start().starts_with('|'))
            .map(|l| l.trim().trim_matches('|').split('|').map(cell).collect())
            .collect();
        // The header and the divider come first.
        assert_eq!(
            rows.first().expect("a header"),
            &[
                "id",
                "text",
                "case rule",
                "polarity",
                "force name",
                "confidence_milli",
                "caps confidence_milli"
            ]
        );
        let body = rows.get(2..).expect("a divider and rows");
        assert_eq!(body.len(), ENTRIES.len());
        for (row, e) in body.iter().zip(ENTRIES) {
            let want = vec![
                e.id.to_owned(),
                e.text.to_owned(),
                (if e.caps_only { "caps" } else { "any" }).to_owned(),
                (if e.polarity == Pos { "pos" } else { "neg" }).to_owned(),
                force_name(e.force).to_owned(),
                e.confidence_milli.to_string(),
                e.caps_confidence_milli.to_string(),
            ];
            assert_eq!(row, &want, "{}", e.id);
        }
    }

    #[test]
    fn the_doc_scope_lists_equal_the_code_lists() {
        let doc = doc();
        let scope = between(&doc, "scope");
        let list = |name: &str| -> Vec<String> {
            let line = scope
                .lines()
                .find_map(|l| l.trim().strip_prefix(name))
                .unwrap_or_else(|| panic!("a line for {name}"));
            line.split_whitespace().map(str::to_owned).collect()
        };
        assert_eq!(list("condition:"), CONDITION_WORDS);
        assert_eq!(list("quantifier:"), QUANTIFIER_WORDS);
    }

    /// Rule names, in both spellings (`G-ADD` of spike C, `add` in the JSON).
    const RULES: &[(&str, &str)] = &[
        ("G-ADD", "add"),
        ("G-REM", "remove"),
        ("G-UP", "up"),
        ("G-DOWN", "down"),
        ("G-UP-MAX", "up_max"),
        ("G-DOWN-MAX", "down_max"),
        ("G-ADD-MODAL", "add_modal"),
        ("G-REM-MODAL", "remove_modal"),
        ("G-FLIP", "flip"),
        ("G-SCOPE-COND", "scope_condition"),
        ("G-SCOPE-QUANT", "scope_quantifier"),
        ("G-SCOPE-REF", "scope_reference"),
    ];

    const CLASSES: &[&str] = &[
        "added",
        "removed",
        "strengthened",
        "weakened",
        "rescoped",
        "reversed",
    ];

    #[test]
    fn the_doc_names_each_rule_in_both_spellings_and_each_class() {
        let doc = doc();
        for (spike, json) in RULES {
            let line = doc
                .lines()
                .find(|l| l.contains(&format!("`{spike}`")))
                .unwrap_or_else(|| panic!("a line for {spike}"));
            assert!(line.contains(&format!("`{json}`")), "{spike}: {line}");
        }
        for class in CLASSES {
            assert!(doc.contains(&format!("`{class}`")), "{class}");
        }
    }

    #[test]
    fn the_doc_lists_the_gaps_and_the_force_order() {
        let doc = doc();
        for gap in [
            "`may`",
            "`MAY NOT`",
            "hyphen",
            "`can`",
            "`only`",
            "`need to`",
            "`has to`",
            "`ensure`",
            "`avoid`",
            "`forbidden`",
            "uncalibrated",
            "mandatory",
            "recommended",
            "permitted",
        ] {
            assert!(doc.contains(gap), "{gap}");
        }
    }

    const VERDICTS: &[&str] = &[
        "fine",
        "safe",
        "ok",
        "approved",
        "good",
        "bad",
        "risky",
        "regression",
        "unsafe",
        "dangerous",
        "better",
        "worse",
    ];

    /// The words of `text`: runs of ASCII letters, lower-cased. `unsafe` is one
    /// word and `safe` is not found inside it.
    fn words(text: &str) -> Vec<String> {
        text.split(|c: char| !c.is_ascii_alphabetic())
            .filter(|w| !w.is_empty())
            .map(str::to_ascii_lowercase)
            .collect()
    }

    #[test]
    fn no_verdict_word_in_an_entry_id_a_rule_name_a_class_or_the_doc() {
        let mut names: Vec<&str> = ENTRIES.iter().map(|e| e.id).collect();
        for (a, b) in RULES {
            names.push(a);
            names.push(b);
        }
        names.extend(CLASSES);
        for name in names {
            for w in words(name) {
                assert!(!VERDICTS.contains(&w.as_str()), "{name}");
            }
        }
        for w in words(&doc()) {
            assert!(!VERDICTS.contains(&w.as_str()), "the doc says {w}");
        }
    }

    // --- every entry, alone ----------------------------------------------

    /// The forms of an entry's text that must match it: the text itself, and for
    /// the other tier its capitalised and upper-case forms and the U+2019 form.
    fn forms(e: &Entry) -> Vec<String> {
        let mut forms = vec![e.text.to_owned()];
        if !e.caps_only {
            let mut cap = e.text.to_owned();
            cap.get_mut(..1)
                .expect("a first byte")
                .make_ascii_uppercase();
            forms.push(cap);
            forms.push(e.text.to_ascii_uppercase());
        }
        let curly: Vec<String> = forms.iter().map(|f| f.replace('\'', "\u{2019}")).collect();
        for f in curly {
            if !forms.contains(&f) {
                forms.push(f);
            }
        }
        forms
    }

    #[test]
    fn every_entry_is_found_alone_in_each_of_its_forms() {
        for e in ENTRIES {
            for form in forms(e) {
                for text in [
                    form.clone(),
                    format!("Say {form} here."),
                    format!("{form}, then"),
                ] {
                    let got = hits(&text);
                    assert_eq!(got.len(), 1, "{} in {text:?}: {got:?}", e.id);
                    assert_eq!(got[0].0, form, "{} in {text:?}", e.id);
                    let all_caps = !form.bytes().any(|b| b.is_ascii_lowercase());
                    // The id: an upper-case form belongs to the caps entry of the
                    // same text when there is one.
                    let want = ENTRIES
                        .iter()
                        .find(|c| {
                            if c.caps_only {
                                c.text == form
                            } else {
                                c.text.eq_ignore_ascii_case(&form.replace('\u{2019}', "'"))
                            }
                        })
                        .expect("an entry for the form");
                    assert_eq!(got[0].1, want.id, "{text:?}");
                    let conf = if all_caps {
                        want.caps_confidence_milli
                    } else {
                        want.confidence_milli
                    };
                    assert_eq!(got[0].2, conf, "{} in {text:?}", e.id);
                }
            }
        }
    }

    #[test]
    fn the_upper_case_tier_matches_exact_upper_case_only() {
        for e in ENTRIES.iter().filter(|e| e.caps_only) {
            let lower = e.text.to_ascii_lowercase();
            let cap = {
                let mut c = lower.clone();
                c.get_mut(..1).expect("a first byte").make_ascii_uppercase();
                c
            };
            for text in [lower, cap] {
                assert!(!ids(&text).contains(&e.id), "{} read as {text:?}", e.id);
            }
        }
        for text in [
            "required",
            "Required",
            "optional",
            "Optional",
            "recommended",
        ] {
            none(text);
        }
        for text in ["not recommended", "Not recommended", "NOT recommended"] {
            none(text);
        }
        none("may");
        none("May");
        none("you may use it");
    }

    #[test]
    fn the_two_tiers_give_two_confidences() {
        one("MUST", "MUST", "caps.must", 1000);
        one("Must", "Must", "lc.must", 600);
        one("must", "must", "lc.must", 600);
        one("SHALL", "SHALL", "caps.shall", 1000);
        one("Shall", "Shall", "lc.shall", 900);
        one("SHOULD", "SHOULD", "caps.should", 1000);
        one("Should", "Should", "ext.should", 500);
        one("Never", "Never", "lc.never", 800);
        one("never", "never", "lc.never", 800);
        one("NEVER", "NEVER", "lc.never", 950);
        one("ALWAYS", "ALWAYS", "lc.always", 950);
        one("Always", "Always", "lc.always", 700);
        one("DO NOT", "DO NOT", "lc.do_not", 800);
        one("Do not", "Do not", "lc.do_not", 800);
        one("MUST Not", "MUST Not", "lc.must_not", 600);
        one("REQUIRED", "REQUIRED", "caps.required", 600);
        one("RECOMMENDED", "RECOMMENDED", "caps.recommended", 800);
        one("OPTIONAL", "OPTIONAL", "caps.optional", 600);
        one(
            "NOT RECOMMENDED",
            "NOT RECOMMENDED",
            "caps.not_recommended",
            1000,
        );
    }

    #[test]
    fn never_at_the_start_of_a_sentence_is_found() {
        one("Never run it. It is slow.", "Never", "lc.never", 800);
        assert_eq!(
            slices("Stop. Never mind. Always stop."),
            ["Never", "Always"]
        );
    }

    // --- the longest form -------------------------------------------------

    #[test]
    fn the_longest_form_is_one_match() {
        one("MUST NOT", "MUST NOT", "caps.must_not", 1000);
        one("**MUST NOT**", "MUST NOT", "caps.must_not", 1000);
        one("MUST\nNOT", "MUST\nNOT", "caps.must_not", 1000);
        one("MUST \n NOT", "MUST \n NOT", "caps.must_not", 1000);
        one("MUST  *NOT*", "MUST  *NOT", "caps.must_not", 1000);
        one("MUST* *NOT", "MUST* *NOT", "caps.must_not", 1000);
        one("SHALL NOT", "SHALL NOT", "caps.shall_not", 1000);
        one("SHOULD NOT", "SHOULD NOT", "caps.should_not", 1000);
        one("should not", "should not", "ext.should_not", 500);
        one(
            "NOT\nRECOMMENDED",
            "NOT\nRECOMMENDED",
            "caps.not_recommended",
            1000,
        );
        one("shall  not", "shall  not", "lc.shall_not", 900);
        one("do   not", "do   not", "lc.do_not", 800);
    }

    #[test]
    fn four_characters_between_the_words_do_not_join() {
        assert_eq!(ids("MUST    NOT"), ["caps.must"]);
        assert_eq!(ids("must \n\n\n not"), ["lc.must"]);
        assert_eq!(ids("do    not"), Vec::<&str>::new());
        assert_eq!(ids("MUST ** NOT"), ["caps.must"]);
    }

    #[test]
    fn an_underscore_cannot_follow_the_first_word() {
        // `must_not` is one word, and `_` is a word character.
        none("must_not");
        none("MUST_ NOT");
        // An underscore may sit later in the gap.
        one("MUST *_NOT", "MUST *_NOT", "caps.must_not", 1000);
    }

    #[test]
    fn a_line_break_of_either_kind_or_a_tab_joins_the_words() {
        one("must\r\nnot", "must\r\nnot", "lc.must_not", 600);
        one("must\tnot", "must\tnot", "lc.must_not", 600);
        // A lone carriage return is a line break, not a word.
        one("must\rnot", "must\rnot", "lc.must_not", 600);
        none("\r");
        none("\r\r\r");
        one("\rmust\r", "must", "lc.must", 600);
    }

    /// Forms of one entry split over two lines: the line break and the prefix of
    /// the container that follows it (spaces, tabs and `>`) are one gap unit.
    /// (text, the match, the entry, its confidence.)
    const SPLIT: &[(&str, &str, &str, u16)] = &[
        (
            "> You MUST\n> NOT run it.",
            "MUST\n> NOT",
            "caps.must_not",
            1000,
        ),
        (
            "> > You MUST\n> > NOT run it.",
            "MUST\n> > NOT",
            "caps.must_not",
            1000,
        ),
        (
            "1. You MUST\n   NOT run it.",
            "MUST\n   NOT",
            "caps.must_not",
            1000,
        ),
        (
            "- You MUST\n  NOT run it.",
            "MUST\n  NOT",
            "caps.must_not",
            1000,
        ),
        (
            "You MUST  \nNOT run it.",
            "MUST  \nNOT",
            "caps.must_not",
            1000,
        ),
        (
            "You MUST\n\t NOT run it.",
            "MUST\n\t NOT",
            "caps.must_not",
            1000,
        ),
        ("> you do\n> not run it", "do\n> not", "lc.do_not", 800),
        (
            "> NOT\n> RECOMMENDED",
            "NOT\n> RECOMMENDED",
            "caps.not_recommended",
            1000,
        ),
        (
            "- you shall\n    not run it",
            "shall\n    not",
            "lc.shall_not",
            900,
        ),
        // Four spaces after a break are a prefix, one unit.
        ("MUST\n    NOT", "MUST\n    NOT", "caps.must_not", 1000),
        // A space and then a break with its prefix are two units.
        ("MUST \n> NOT", "MUST \n> NOT", "caps.must_not", 1000),
    ];

    #[test]
    fn a_line_break_and_the_prefix_of_its_container_are_one_gap_unit() {
        for &(text, slice, id, confidence) in SPLIT {
            one(text, slice, id, confidence);
        }
    }

    #[test]
    fn a_split_form_reads_the_same_with_crlf_and_with_lf() {
        for &(text, slice, id, confidence) in SPLIT {
            let crlf = text.replace('\n', "\r\n");
            let want = slice.replace('\n', "\r\n");
            one(&crlf, &want, id, confidence);
            // And with a lone carriage return for a line break.
            let cr = text.replace('\n', "\r");
            one(&cr, &slice.replace('\n', "\r"), id, confidence);
        }
    }

    #[test]
    fn a_prefix_of_tabs_and_marks_after_a_break_is_one_unit() {
        for text in [
            "MUST\n\t\t\t\tNOT",
            "MUST\n \t>\t > \tNOT",
            "MUST\r\n\t\t\t\t\t\tNOT",
            "MUST\n>>>>>>>>>>NOT",
        ] {
            assert_eq!(ids(text), ["caps.must_not"], "{text:?}");
        }
    }

    /// The work of the gap scan, on a text that is masked already, so that only
    /// `find_modals_in` counts: every byte of a gap is a step.
    fn gap_work(text: &[u8]) -> u64 {
        let mut work = 0;
        let _ = find_modals_in(text, &mut work);
        work
    }

    #[test]
    fn the_gap_scan_counts_each_byte_it_reads() {
        // One byte more in the gap is one step more, for each kind of unit.
        assert!(gap_work(b"MUST  NOT") > gap_work(b"MUST NOT"));
        assert!(gap_work(b"MUST\r\nNOT") > gap_work(b"MUST\nNOT"));
        assert!(gap_work(b"MUST\n    NOT") > gap_work(b"MUST\n NOT"));
        assert!(gap_work(b"MUST\n>>>>NOT") > gap_work(b"MUST\n>NOT"));
        for n in [1000usize, 4000] {
            let spaces = format!("MUST\n{}NOT", " ".repeat(n));
            let marks = format!("MUST\n{}NOT", "> ".repeat(n / 2));
            for text in [spaces, marks] {
                let w = gap_work(text.as_bytes());
                let n = n as u64;
                assert!(n <= w && w <= 4 * n + 64, "work {w} for a gap of {n}");
            }
        }
    }

    #[test]
    fn a_gap_of_two_line_breaks_or_of_four_units_does_not_join() {
        for text in [
            "MUST\n\nNOT",
            "MUST\r\n\r\nNOT",
            "MUST\n>\n> NOT",
            "MUST\n> \n> NOT",
            "MUST   \nNOT",
            "MUST   \r\nNOT",
            "MUST \n> *_NOT",
        ] {
            assert_eq!(ids(text), ["caps.must"], "{text:?}");
        }
        // A prefix is not a gap before the line break.
        assert_eq!(ids("MUST> NOT"), ["caps.must"]);
        assert_eq!(ids("MUST >> NOT"), ["caps.must"]);
    }

    #[test]
    fn may_not_matches_nothing_across_a_line_break_and_its_prefix() {
        for text in ["MAY\n> NOT", "MAY\r\n   NOT", "MAY \n NOT", "> MAY\n> NOT"] {
            none(text);
        }
        // A year after a month is still skipped, and `MAY` before a second line
        // break is a modal.
        none("MAY 2026");
        assert_eq!(ids("MAY\n\nNOT"), ["caps.may"]);
    }

    #[test]
    fn a_longer_word_after_the_first_word_leaves_the_first_alone() {
        assert_eq!(ids("MUST NOTE"), ["caps.must"]);
        assert_eq!(ids("must nothing"), ["lc.must"]);
        assert_eq!(ids("do notable"), Vec::<&str>::new());
        assert_eq!(ids("shall note"), ["lc.shall"]);
    }

    #[test]
    fn a_match_ends_before_the_next_match_starts() {
        assert_eq!(slices("MUST NOT RECOMMENDED"), ["MUST NOT", "RECOMMENDED"]);
        assert_eq!(slices("must never, always"), ["must", "never", "always"]);
        assert_eq!(slices("SHOULD MUST"), ["SHOULD", "MUST"]);
    }

    // --- whole words ------------------------------------------------------

    #[test]
    fn a_letter_digit_underscore_or_hyphen_next_to_a_word_ends_the_match() {
        for text in [
            "must-have",
            "do-not-use",
            "never-ending",
            "must_not",
            "_must",
            "musty",
            "rumust",
            "must2",
            "2must",
            "-must",
            "pre-never",
            "alwaysx",
            "xnever",
            "MUST-NOT",
            "SHOULDER",
            "REQUIREDx",
            "dont",
            "donot",
        ] {
            none(text);
        }
    }

    #[test]
    fn other_neighbours_do_not_end_a_match() {
        for (text, word) in [
            ("(must)", "must"),
            ("must,", "must"),
            ("Must.", "Must"),
            ("*must*", "must"),
            ("**never**", "never"),
            ("[never]", "never"),
            ("a/never/b", "never"),
            ("1. must", "must"),
            ("'must'", "must"),
            ("must:", "must"),
        ] {
            assert_eq!(slices(text), [word], "{text:?}");
        }
    }

    #[test]
    fn contractions_match_with_either_apostrophe() {
        one("mustn't", "mustn't", "lc.mustnt", 600);
        one("mustn\u{2019}t", "mustn\u{2019}t", "lc.mustnt", 600);
        one("MUSTN'T", "MUSTN'T", "lc.mustnt", 600);
        one("don't", "don't", "lc.dont", 800);
        one("Don\u{2019}t do it", "Don\u{2019}t", "lc.dont", 800);
        one("shouldn't", "shouldn't", "ext.shouldnt", 500);
        one("shouldn\u{2019}t", "shouldn\u{2019}t", "ext.shouldnt", 500);
        none("don'tx");
        none("don't-do");
        none("mustn'");
        none("don\u{2018}t");
    }

    // --- MAY --------------------------------------------------------------

    #[test]
    fn may_in_capitals_is_a_modal() {
        one("MAY", "MAY", "caps.may", 1000);
        one("Version 0 MAY use it", "MAY", "caps.may", 1000);
        one("an agent MAY", "MAY", "caps.may", 1000);
        one("MAY 12345", "MAY", "caps.may", 1000);
        one("MAY 5 use", "MAY", "caps.may", 1000);
        one("MAY, 2026", "MAY", "caps.may", 1000);
        one("MAY 5thing", "MAY", "caps.may", 1000);
        // An ordinal suffix with no day is no month.
        one("MAY st use", "MAY", "caps.may", 1000);
        one("MAY th", "MAY", "caps.may", 1000);
    }

    #[test]
    fn may_before_a_year_or_a_day_is_a_month() {
        for text in [
            "MAY 2026",
            "MAY  2026",
            "in MAY 2026",
            "5 MAY 2026",
            "MAY 5th",
            "MAY 1st",
            "MAY 22nd",
            "MAY 23rd",
            "MAY 5TH",
        ] {
            none(text);
        }
        // Only the month is skipped.
        assert_eq!(slices("MAY 2026 and MAY"), ["MAY"]);
    }

    #[test]
    fn may_not_matches_nothing_at_all() {
        for text in [
            "MAY NOT",
            "MAY  NOT",
            "MAY\nNOT",
            "**MAY NOT**",
            "MAY not",
            "MAY *NOT*",
        ] {
            none(text);
        }
        assert_eq!(ids("MAY NOTE"), ["caps.may"]);
        assert_eq!(ids("MAY NOTHING"), ["caps.may"]);
        assert_eq!(ids("MAY    NOT"), ["caps.may"]);
        assert_eq!(ids("MAY NOT MUST"), ["caps.must"]);
    }

    // --- masked zones -----------------------------------------------------

    fn masked(text: &str) -> Vec<u8> {
        let m = mask(text, &mut 0);
        assert_eq!(m.len(), text.len());
        m
    }

    fn marks(text: &str) -> String {
        masked(text)
            .iter()
            .map(|&b| if b == 1 { '#' } else { char::from(b) })
            .collect()
    }

    #[test]
    fn the_mask_has_the_length_of_the_text_and_keeps_what_it_does_not_mask() {
        assert_eq!(marks(""), "");
        assert_eq!(marks("x"), "x");
        assert_eq!(marks("a plain must"), "a plain must");
        assert_eq!(masked("é must"), "é must".as_bytes());
    }

    #[test]
    fn a_code_span_is_masked() {
        assert_eq!(marks("a `must` b"), "a ###### b");
        assert_eq!(marks("``a ` b`` c"), "######### c");
        assert_eq!(marks("`unpaired must"), "`unpaired must");
        assert_eq!(slices("`must` never"), ["never"]);
        assert_eq!(slices("``a ` must`` never"), ["never"]);
        one("`must", "must", "lc.must", 600);
        none("`never`");
        none("```\nalways\n```");
    }

    #[test]
    fn a_link_destination_is_masked_to_the_matching_bracket() {
        assert_eq!(marks("[t](u) z"), "[t#### z");
        assert_eq!(marks("[t](a(b)c) z"), "[t######## z");
        assert_eq!(slices("[doc](never.md) must"), ["must"]);
        assert_eq!(slices("[doc](a(b)never) must"), ["must"]);
        assert_eq!(slices("[never](x) must"), ["never", "must"]);
        assert_eq!(slices("![must](img.png) never"), ["must", "never"]);
    }

    #[test]
    fn a_destination_with_no_closer_masks_nothing() {
        assert_eq!(marks("](a never"), "](a never");
        one("see ](a never", "never", "lc.never", 800);
        // The parentheses never balance.
        assert_eq!(slices("[x](a(b never) must"), ["never", "must"]);
        // Once a search has run to the end, a later opener is not searched. For
        // a link destination that is a known gap (#185): `](a [x](n) b` leaves
        // `](n)` unmasked. This assertion pins the behaviour as it is.
        assert_eq!(marks("](a(b ](c) x"), "](a(b ](c) x");
    }

    #[test]
    fn a_bare_url_is_masked_to_white_space() {
        assert_eq!(marks("see http://a.b/c d"), "see ############ d");
        assert_eq!(slices("https://x.test/must/never now never"), ["never"]);
        none("http://a.test/must");
        none("ftp://a.test/never");
        none("HTTP://A.TEST/NEVER");
        none("(see https://x.test/never)");
        assert_eq!(slices("http://x/y\nmust"), ["must"]);
        assert_eq!(slices("http://x/y\tmust"), ["must"]);
        // A scheme with no host is still a URL for the mask.
        none("https://never");
        // A word that only looks like a scheme is text.
        assert_eq!(slices("http: never"), ["never"]);
        assert_eq!(slices("shttp://x never"), ["never"]);
    }

    #[test]
    fn an_html_tag_or_an_autolink_is_masked() {
        assert_eq!(marks("<b>x</b>"), "###x####");
        assert_eq!(slices("<a href=\"x\">must</a>"), ["must"]);
        none("<span class=\"never\">x</span>");
        none("<https://x.test/never>");
        none("<!-- never -->");
        none("<?x never ?>");
        none("</never>");
        assert_eq!(slices("a < b must"), ["must"]);
        assert_eq!(slices("<3 never"), ["never"]);
        assert_eq!(slices("<b never > must"), ["must"]);
        // Only a letter, `/`, `!` or `?` opens a tag.
        assert_eq!(slices("a < never > b"), ["never"]);
        assert_eq!(slices("<3 never >"), ["never"]);
        assert_eq!(slices("<_ never >"), ["never"]);
        assert_eq!(slices("<\u{e9} never >"), ["never"]);
    }

    #[test]
    fn a_tag_with_no_closer_masks_nothing() {
        assert_eq!(marks("<b never"), "<b never");
        one("<b never", "never", "lc.never", 800);
        assert_eq!(slices("<a <b never"), ["never"]);
        // After a failed search, a later tag is not searched either.
        assert_eq!(marks("<a x <b"), "<a x <b");
    }

    #[test]
    fn an_opener_inside_a_code_span_starts_nothing() {
        assert_eq!(slices("`](` never )"), ["never"]);
        assert_eq!(slices("`<a` never >"), ["never"]);
        assert_eq!(slices("`http://x` never"), ["never"]);
        // The mask of the code span stays whole when a destination ends inside it.
        assert_eq!(marks("](a `b) c` never").get(..10), Some("##########"));
        assert_eq!(slices("](a `b) c` never"), ["never"]);
    }

    #[test]
    fn a_modal_that_is_the_whole_quoted_token_is_a_mention() {
        none("\"always\"");
        none("\u{201c}never\u{201d}");
        none("\"must not\"");
        none("\"MUST NOT\"");
        none("\"don't\"");
        none("\"never\u{201d}");
        none("\u{201c}never\"");
        none("He wrote \"never\".");
        assert_eq!(slices("say \"always\" and always"), ["always"]);
        assert_eq!(ids("\"never run\""), ["lc.never"]);
        assert_eq!(ids("\u{201c}never run\u{201d}"), ["lc.never"]);
        assert_eq!(ids("\"never"), ["lc.never"]);
        assert_eq!(ids("never\""), ["lc.never"]);
        assert_eq!(ids("'always'"), ["lc.always"]);
        assert_eq!(ids("\"do not use\""), ["lc.do_not"]);
        assert_eq!(ids("\" never \""), ["lc.never"]);
    }

    // --- unicode, edges ---------------------------------------------------

    #[test]
    fn a_modal_next_to_multi_byte_text_is_found_on_char_boundaries() {
        assert_eq!(hits("é must").len(), 1);
        one("日本must語", "must", "lc.must", 600);
        one("é never", "never", "lc.never", 800);
        one("NEVER\u{2019}s", "NEVER", "lc.never", 950);
        one(
            "\u{1f600}MUST NOT\u{1f600}",
            "MUST NOT",
            "caps.must_not",
            1000,
        );
        one("don\u{2019}t\u{2019}", "don\u{2019}t", "lc.dont", 800);
        assert_eq!(hits("é must").first().map(|h| h.0.as_str()), Some("must"));
        let found = find_modals("é must", &mut 0);
        assert_eq!(found.first().map(|f| f.range.clone()), Some(3..7));
    }

    #[test]
    fn empty_and_one_byte_texts_are_safe() {
        for text in [
            "", " ", "m", "M", "\u{1}", "`", "<", "]", "(", ")", "\"", "\u{201d}", "é",
        ] {
            none(text);
            assert_eq!(masked(text).len(), text.len());
        }
        let mut work = 0;
        assert!(find_modals("", &mut work).is_empty());
        assert_eq!(work, 0);
        let mut work = 0;
        let _ = find_modals("m", &mut work);
        assert!(work <= 40);
    }

    #[test]
    fn the_result_is_the_same_every_time() {
        let text = "MUST NOT a `must` never http://x/never <b>always</b> [x](y) \"never\" do not";
        let a = find_modals(text, &mut 0);
        assert_eq!(a, find_modals(text, &mut 0));
        assert_eq!(slices(text), ["MUST NOT", "never", "always", "do not"]);
    }

    // --- hostile input ----------------------------------------------------

    fn linear(text: &str) -> usize {
        let mut work = 0;
        let found = find_modals(text, &mut work);
        assert!(
            work <= 40 * text.len() as u64,
            "work {work} for {} bytes",
            text.len()
        );
        let mut mask_work = 0;
        let _ = mask(text, &mut mask_work);
        assert!(mask_work <= 40 * text.len() as u64, "mask work {mask_work}");
        found.len()
    }

    #[test]
    fn a_text_of_only_must_is_linear() {
        let text = "must ".repeat(100_000);
        assert_eq!(linear(&text), 100_000);
        let text = "MUST NOT ".repeat(50_000);
        assert_eq!(linear(&text), 50_000);
        let text = "a ".repeat(500_000);
        assert_eq!(linear(&text), 0);
    }

    #[test]
    fn a_mebibyte_of_backticks_is_linear() {
        assert_eq!(linear(&"`".repeat(1 << 20)), 0);
        assert_eq!(linear(&"`a".repeat(1 << 19)), 0);
        // Backticks pair up, so every second `must` is inside a span.
        assert_eq!(linear(&"` must ".repeat(100_000)), 50_000);
    }

    #[test]
    fn a_mebibyte_of_link_openers_is_linear() {
        assert_eq!(linear(&"](".repeat(1 << 19)), 0);
        assert_eq!(linear(&format!("]({}", "(".repeat(1 << 20))), 0);
        assert_eq!(linear(&"]()".repeat(300_000)), 0);
        assert_eq!(linear(&"](a) must ".repeat(100_000)), 100_000);
    }

    #[test]
    fn unclosed_openers_are_linear() {
        assert_eq!(linear(&"<a".repeat(100_000)), 0);
        assert_eq!(linear(&"<b ".repeat(10_000)), 0);
        assert_eq!(linear(&"](".repeat(10_000)), 0);
        assert_eq!(linear(&"<a ]( ".repeat(10_000)), 0);
        assert_eq!(linear(&"<a must ".repeat(10_000)), 10_000);
        assert_eq!(linear(&"](a must ".repeat(10_000)), 10_000);
        assert_eq!(linear(&format!("<a{}>", " <a".repeat(100_000))), 0);
        assert_eq!(linear(&"http://".repeat(100_000)), 0);
    }

    #[test]
    fn many_may_and_digits_are_linear() {
        assert_eq!(linear(&"MAY ".repeat(100_000)), 100_000);
        assert_eq!(linear(&"MAY 1 ".repeat(100_000)), 100_000);
        assert_eq!(linear(&"MAY 2026 ".repeat(100_000)), 0);
        assert_eq!(linear(&format!("MAY {}", "1".repeat(1 << 20))), 1);
        assert_eq!(linear(&format!("MAY{}", " ".repeat(1 << 20))), 1);
        assert_eq!(linear(&"MAY NOT ".repeat(100_000)), 0);
        assert_eq!(linear(&format!("MUST{}NOT", " ".repeat(1 << 20))), 1);
    }

    #[test]
    fn long_runs_of_gap_bytes_after_a_first_word_are_linear() {
        let n: usize = 512 * 1024;
        assert_eq!(linear(&format!("must\n{}", " >\t".repeat(n / 3))), 1);
        assert_eq!(linear(&format!("MUST\r\n{}", "> ".repeat(n / 2))), 1);
        assert_eq!(linear(&"must\n> ".repeat(n / 7)), n / 7);
        assert_eq!(linear(&"must \n>>>>> ".repeat(n / 11)), n / 11);
        assert_eq!(linear(&format!("MAY\n{}", ">".repeat(n))), 1);
        assert_eq!(linear(&"MAY\n> ".repeat(n / 7)), n / 7);
        assert_eq!(linear(&format!("MUST{}NOT", "\n".repeat(n))), 1);
        assert_eq!(linear(&"must\n \n \n ".repeat(n / 10)), n / 10);
        assert_eq!(linear(&"do \t>\n>\t ".repeat(n / 8)), 0);
        assert_eq!(linear(&format!("MUST\n{} NOT", " ".repeat(n))), 1);
    }

    /// Pieces that stress every rule, joined at random.
    #[test]
    fn random_hostile_texts_hold_every_invariant() {
        const PIECES: &[&str] = &[
            "must", "MUST", "NOT", "not", " ", "  ", "`", "``", "](", "(", ")", "<a", "<", ">",
            "\"", "\u{201c}", "\u{201d}", "MAY", "2026", "5th", "\u{2019}", "don", "'t", "*", "_",
            "\n", "\r", "é", "http://", "-", "never", "do ", "SHOULD", "x", "1",
        ];
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(state >> 33).expect("fits")
        };
        for _ in 0..3000 {
            let n = next() % 24;
            let text: String = (0..n).map(|_| PIECES[next() % PIECES.len()]).collect();
            let mut work = 0;
            let found = find_modals(&text, &mut work);
            assert!(work <= 40 * text.len() as u64, "{text:?}");
            let m = mask(&text, &mut 0);
            assert_eq!(m.len(), text.len(), "{text:?}");
            let mut at = 0;
            for f in &found {
                assert!(
                    f.range.start >= at && f.range.start < f.range.end,
                    "{text:?}"
                );
                assert!(text.is_char_boundary(f.range.start), "{text:?}");
                assert!(text.is_char_boundary(f.range.end), "{text:?}");
                at = f.range.end;
                // A hit never covers a masked byte.
                assert!(
                    m.get(f.range.clone()).is_some_and(|s| !s.contains(&1)),
                    "{text:?}"
                );
                assert!(ENTRIES.get(f.entry).is_some(), "{text:?}");
            }
            assert_eq!(found, find_modals(&text, &mut 0), "{text:?}");
        }
    }

    #[test]
    fn the_step_counter_counts_what_the_scan_reads() {
        let mask_steps = |text: &str| {
            let mut work = 0;
            let _ = mask(text, &mut work);
            work
        };
        assert!(mask_steps("plain words") >= 11);
        // A search that runs to the end is counted, and the pass then reads the
        // same bytes once more.
        let rest = "a".repeat(1000);
        assert!(mask_steps(&format!("]({rest}")) >= 2000);
        assert!(mask_steps(&format!("<b {rest}")) >= 2000);
        // `find_modals` adds a pass, and a few steps for each entry at a word start.
        let mut work = 0;
        let _ = find_modals("a b c d", &mut work);
        assert!(work >= (4 * ENTRIES.len()) as u64, "work {work}");
        // A byte that starts no word costs a step or two.
        let text = "!".repeat(1 << 16);
        let mut work = 0;
        let _ = find_modals(&text, &mut work);
        assert!(work <= 4 * text.len() as u64, "work {work}");
        // The mask reads each byte once and so does the scan.
        assert!(work >= 2 * text.len() as u64, "work {work}");
    }

    #[test]
    fn find_modals_in_reads_a_text_that_is_already_masked() {
        for text in [
            "",
            "MUST NOT a `must` never http://x/never <b>always</b> [x](y)",
            "Say \"never\" and never.",
            "MAY 2026 and MAY run",
        ] {
            let masked = mask(text, &mut 0);
            let (mut a, mut b) = (0, 0);
            let direct = find_modals(text, &mut a);
            let mut mask_work = 0;
            let _ = mask(text, &mut mask_work);
            let split = find_modals_in(&masked, &mut b);
            assert_eq!(split, direct, "{text:?}");
            assert_eq!(b + mask_work, a, "{text:?}");
        }
    }

    /// The verifier finds the entry of a modal by its id (`graph_wording`), so an
    /// id must name one row.
    #[test]
    fn the_ids_of_the_table_are_unique() {
        let mut ids: Vec<&str> = ENTRIES.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), before);
    }
}
