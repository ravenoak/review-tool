//! Sentences of a clause (M3.1, Task 49; spike A, section 6).
//!
//! `sentences` splits the text of a paragraph, a table row or a heading into
//! sentences, as byte ranges into that text. The base is the sentence bounds of
//! UAX #29 (`split_sentence_bound_indices`). Four rules from the spike repair what
//! the plain split gets wrong on governance prose:
//!
//! 1. **Soft breaks.** A line break is a space. A paragraph is one run of wrapped
//!    prose, so a wrapped line is not a new sentence.
//! 2. **Inline code.** Every byte of a code span is masked, so a period inside
//!    `` `a. B` `` ends nothing. The mask is upper case, so a span that starts a
//!    sentence still starts one.
//! 3. **Abbreviations.** A segment is joined to the next one when its last word is
//!    in `ABBREVIATIONS`, or in `BEFORE_DIGIT` and a digit follows, or is a bare
//!    list marker such as `1.`. `ms.` is not in the list: `930 ms. The rest` ends a
//!    sentence. Neither is `etc.` or a single capital letter.
//! 4. **Closing markup.** A run of `*`, `_` or `~` that follows a sentence end
//!    with no space stays with that sentence (`**Never run.** Next`).
//!
//! The masked copy has the same length as the text, so every offset is valid in
//! the text. Each range is non-empty, trimmed, and on char boundaries. The ranges
//! are in order and do not overlap. Nothing here panics, and the work is linear
//! (see `work`): a code span is paired with the next run of backticks of the same
//! length by a table built in one pass, not by a scan to the end of the text.
//!
//! Known gaps, all on the safe side for a diff: `Rules: A. B. C.` splits into
//! three; a sentence that ends in a listed abbreviation (`in the U.S. Then we`) is
//! joined with the next; UAX #29 does not break before a lowercase word, so
//! `stop. [see](x) for` stays one sentence; a backslash before a backtick is not
//! read. The list is English only.

use std::collections::BTreeMap;
use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// Words after which a period never ends a sentence, lower case. `ms.` is not
/// here: it joined `930 ms. The rest` (spike A). `etc.` is not here either:
/// `Fix A, B, etc. Then stop.` is a sentence end.
pub(crate) const ABBREVIATIONS: &[&str] = &[
    "e.g.", "i.e.", "vs.", "cf.", "mr.", "mrs.", "dr.", "approx.", "incl.", "esp.", "u.s.",
];

/// Words that join the next segment only when it starts with a digit
/// (`No. 5`, `fig. 3`), lower case.
pub(crate) const BEFORE_DIGIT: &[&str] =
    &["no.", "fig.", "sec.", "art.", "para.", "p.", "pp.", "v."];

/// The four rules, each on or off. Only the tests turn one off.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rules {
    pub soft_breaks: bool,
    pub code: bool,
    pub abbreviations: bool,
    pub closing: bool,
}

impl Rules {
    pub(crate) const ALL: Rules = Rules {
        soft_breaks: true,
        code: true,
        abbreviations: true,
        closing: true,
    };
}

/// The sentences of `text` as byte ranges into it. The clause stage reads the
/// sentences of a clause through `split_counted`; M3.2 and M3.3 read them for the
/// spans of a match and of a modal word, and then drop `cfg(test)`.
#[cfg(test)]
pub(crate) fn sentences(text: &str) -> Vec<Range<usize>> {
    split_counted(text, Rules::ALL, &mut 0)
}

/// The longest last word, in bytes, that can be an abbreviation or a list marker.
const MAX_WORD: usize = 16;

/// `sentences` under `rules`, adding the steps it takes to `work`: one for each
/// byte masked, each run of backticks, each segment, and each character looked
/// at for the last word. A test bounds `work` by the length of the text.
pub(crate) fn split_counted(text: &str, rules: Rules, work: &mut u64) -> Vec<Range<usize>> {
    let masked = mask(text, rules, work);
    let m = masked.as_str();
    *work += m.len() as u64;
    let segments: Vec<(usize, &str)> = m.split_sentence_bound_indices().collect();
    let mut out = Vec::new();
    // Where the sentence being built starts, if a segment has been joined to it.
    let mut start: Option<usize> = None;
    // A run of `*`, `_` or `~` that closes the previous sentence is not a segment
    // of its own: the segments inside `..skip_to` are skipped.
    let mut skip_to = 0usize;
    for (i, (offset, segment)) in segments.iter().enumerate() {
        *work += 1;
        let segment_end = offset + segment.len();
        if segment_end <= skip_to {
            continue;
        }
        let st = *start.get_or_insert((*offset).max(skip_to));
        let mut end = segment_end;
        let next = segments.get(i + 1).map(|(_, n)| *n);
        if rules.closing
            && let Some(next) = next
        {
            let run = next
                .bytes()
                .take_while(|c| matches!(c, b'*' | b'_' | b'~'))
                .count();
            *work += run as u64;
            if run > 0 && !segment.ends_with(char::is_whitespace) {
                end += run;
                skip_to = end;
            }
        }
        if rules.abbreviations
            && let Some(next) = next
            && m.get(st..end).is_some_and(|s| joins(s, next, work))
        {
            continue;
        }
        if let Some(raw) = text.get(st..end) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let at = st + (raw.len() - raw.trim_start().len());
                out.push(at..at + trimmed.len());
            }
        }
        start = None;
    }
    out
}

/// A same-length copy of `text` for the splitter: with the soft-break rule each
/// line break is a space, and with the code rule each byte of a code span is `X`
/// (upper case, so a span that starts a sentence still starts one) and each space
/// in it stays.
fn mask(text: &str, rules: Rules, work: &mut u64) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    *work += bytes.len() as u64;
    if rules.soft_breaks {
        for b in &mut out {
            if matches!(*b, b'\n' | b'\r') {
                *b = b' ';
            }
        }
    }
    if rules.code {
        mask_code(bytes, &mut out, work);
    }
    // Only ASCII bytes were written, and whole code spans were overwritten
    // between two backticks, so `out` is UTF-8. The fallback is never taken.
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// The code spans of `bytes` as byte ranges: each range covers the opening run of
/// backticks, the bytes between and the closing run. A run with no partner is no
/// span. The ranges are in order and do not overlap.
///
/// RED stub (Task 55): returns nothing until the code is moved out of `mask_code`.
#[allow(dead_code)]
pub(crate) fn code_span_ranges(_bytes: &[u8], _work: &mut u64) -> Vec<Range<usize>> {
    Vec::new()
}

/// A code span is a run of backticks and the next run of the same length: the
/// bytes between them and the two runs are masked. A run that has no partner is
/// text. Each run looks up its partner in a table made in one pass from the end,
/// so a text of many unmatched runs does not take a scan to the end for each.
fn mask_code(bytes: &[u8], out: &mut [u8], work: &mut u64) {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'`') {
            let from = i;
            while bytes.get(i) == Some(&b'`') {
                i += 1;
            }
            runs.push((from, i - from));
        } else {
            i += 1;
        }
    }
    *work += runs.len() as u64;
    // The index of the next run of the same length, for each run.
    let mut partner: Vec<Option<usize>> = vec![None; runs.len()];
    let mut next_of_len: BTreeMap<usize, usize> = BTreeMap::new();
    for (r, &(_, len)) in runs.iter().enumerate().rev() {
        partner[r] = next_of_len.insert(len, r);
    }
    *work += runs.len() as u64;
    let mut r = 0;
    while let Some(&(from, _)) = runs.get(r) {
        *work += 1;
        match partner
            .get(r)
            .copied()
            .flatten()
            .and_then(|j| runs.get(j).map(|&(s, l)| (j, s + l)))
        {
            Some((j, to)) => {
                if let Some(span) = out.get_mut(from..to) {
                    *work += span.len() as u64;
                    for b in span {
                        if *b != b' ' {
                            *b = b'X';
                        }
                    }
                }
                r = j + 1;
            }
            None => r += 1,
        }
    }
}

/// Does the sentence built so far, `so_far`, end in a word that is no sentence
/// end, given that `next` is the segment after it?
fn joins(so_far: &str, next: &str, work: &mut u64) -> bool {
    let text = so_far.trim_end();
    let word = last_word(text, work);
    let word = word
        .trim_start_matches(['(', '"', '\'', '*', '_'])
        .to_lowercase();
    if word.is_empty() {
        return false;
    }
    if ABBREVIATIONS.contains(&word.as_str()) {
        return true;
    }
    if BEFORE_DIGIT.contains(&word.as_str()) {
        return next.starts_with(|c: char| c.is_ascii_digit());
    }
    // A bare list marker such as `1.`, with nothing before it.
    word.len() >= 2
        && word.ends_with('.')
        && word
            .bytes()
            .take(word.len() - 1)
            .all(|b| b.is_ascii_digit())
        && text.len() == word.len()
}

/// The last word of `s` (no trailing white space), or "" if it is longer than
/// `MAX_WORD`, which no abbreviation is. Looks at no more than `MAX_WORD + 1`
/// characters.
fn last_word<'a>(s: &'a str, work: &mut u64) -> &'a str {
    let mut from = s.len();
    for (i, c) in s.char_indices().rev() {
        *work += 1;
        if c.is_whitespace() {
            break;
        }
        from = i;
        if s.len() - from > MAX_WORD {
            return "";
        }
    }
    s.get(from..).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_segmentation::UnicodeSegmentation;

    /// The rule a case shows. `Plain` means no rule changes the result.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Rule {
        Plain,
        SoftBreaks,
        Code,
        Abbreviations,
        Closing,
    }

    fn without(rule: Rule) -> Rules {
        let mut r = Rules::ALL;
        match rule {
            Rule::Plain => {}
            Rule::SoftBreaks => r.soft_breaks = false,
            Rule::Code => r.code = false,
            Rule::Abbreviations => r.abbreviations = false,
            Rule::Closing => r.closing = false,
        }
        r
    }

    fn pieces(text: &str, rules: Rules) -> Vec<&str> {
        split_counted(text, rules, &mut 0)
            .into_iter()
            .map(|r| text.get(r).expect("a range of the text"))
            .collect()
    }

    fn spans(text: &str) -> (Vec<Range<usize>>, u64) {
        let mut work = 0;
        let r = code_span_ranges(text.as_bytes(), &mut work);
        (r, work)
    }

    #[test]
    fn code_span_ranges_pairs_runs_of_equal_length() {
        assert_eq!(spans("a `b` c").0, vec![2..5]);
        assert_eq!(spans("`a` `b`").0, vec![0..3, 4..7]);
        assert_eq!(spans("x ``a`b`` y").0, vec![2..9]);
        assert_eq!(spans("`a``b`").0, vec![0..3]);
    }

    #[test]
    fn code_span_ranges_skips_a_run_with_no_partner() {
        assert!(spans("no code").0.is_empty());
        assert!(spans("one ` only").0.is_empty());
        assert!(spans("`a`` b").0.is_empty());
        assert!(spans("").0.is_empty());
        // The unpaired run does not hide the pair after it.
        assert_eq!(spans("`` x `a` y").0, vec![6..9]);
    }

    #[test]
    fn code_span_ranges_counts_its_steps() {
        // Two runs: one step each for the first table, the partner table, and
        // one for the single pair visited.
        assert_eq!(spans("`a`").1, 5);
        assert_eq!(spans("plain").1, 0);
    }

    #[test]
    fn code_span_ranges_is_linear_on_hostile_input() {
        for text in ["`".repeat(1 << 20), "`a".repeat(1 << 19)] {
            let (_, work) = spans(&text);
            assert!(work <= 4 * text.len() as u64, "work {work}");
        }
    }

    /// What the plain UAX #29 split gives, trimmed.
    fn plain(text: &str) -> Vec<&str> {
        text.split_sentence_bounds()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// The 40 cases of spike A, section 6: the rule that changes the result
    /// (or `Plain`), the text, and the sentences. The sentences are what a person
    /// reads, except the last case, which is a known gap and pins what the
    /// post-pass gives.
    #[allow(clippy::type_complexity)]
    fn cases() -> Vec<(&'static str, Rule, &'static str, Vec<&'static str>)> {
        use Rule::*;
        vec![
            (
                "e.g. before a lower case word",
                Plain,
                "Use a tool, e.g. a linter. Then stop.",
                vec!["Use a tool, e.g. a linter.", "Then stop."],
            ),
            (
                "e.g. before a capital joins",
                Abbreviations,
                "Use a tool, e.g. Clippy. Then stop.",
                vec!["Use a tool, e.g. Clippy.", "Then stop."],
            ),
            (
                "i.e. before a lower case word",
                Plain,
                "Run it, i.e. the gate. Then stop.",
                vec!["Run it, i.e. the gate.", "Then stop."],
            ),
            (
                "etc. before a lower case word",
                Plain,
                "Fix A, B, etc. and C. Then stop.",
                vec!["Fix A, B, etc. and C.", "Then stop."],
            ),
            (
                "etc. before a capital ends the sentence",
                Plain,
                "Fix A, B, etc. Then stop.",
                vec!["Fix A, B, etc.", "Then stop."],
            ),
            (
                "ADR number",
                Plain,
                "See ADR 0012. Then act.",
                vec!["See ADR 0012.", "Then act."],
            ),
            (
                "ruling number",
                Plain,
                "This is ruled in R34. It applies to all.",
                vec!["This is ruled in R34.", "It applies to all."],
            ),
            (
                "path in code, which a plain split keeps whole",
                Plain,
                "Edit `docs/adr/0012.md` first. Then commit.",
                vec!["Edit `docs/adr/0012.md` first.", "Then commit."],
            ),
            (
                "bare path",
                Plain,
                "Edit docs/adr/0012.md first. Then commit.",
                vec!["Edit docs/adr/0012.md first.", "Then commit."],
            ),
            (
                "file name before a sentence end",
                Plain,
                "Do not touch Cargo.lock. Run task ci.",
                vec!["Do not touch Cargo.lock.", "Run task ci."],
            ),
            (
                "file name at the end",
                Plain,
                "The rule is in AGENTS.md. It applies.",
                vec!["The rule is in AGENTS.md.", "It applies."],
            ),
            (
                "version number",
                Plain,
                "Requires v1.2.3 or later. Next one.",
                vec!["Requires v1.2.3 or later.", "Next one."],
            ),
            (
                "ellipsis before a lower case word",
                Plain,
                "Wait... then go. Done.",
                vec!["Wait... then go.", "Done."],
            ),
            (
                "ellipsis before a capital",
                Plain,
                "Wait... Then go. Done.",
                vec!["Wait...", "Then go.", "Done."],
            ),
            (
                "Mr. joins",
                Abbreviations,
                "Mr. Smith agreed. Done.",
                vec!["Mr. Smith agreed.", "Done."],
            ),
            (
                "Dr. and Mrs. join",
                Abbreviations,
                "Dr. Who and Mrs. Jones agree.",
                vec!["Dr. Who and Mrs. Jones agree."],
            ),
            (
                "closing quote",
                Plain,
                "He said \"stop.\" Then left.",
                vec!["He said \"stop.\"", "Then left."],
            ),
            (
                "period inside a closing paren",
                Plain,
                "The rule holds (see above.) Next sentence.",
                vec!["The rule holds (see above.)", "Next sentence."],
            ),
            (
                "period after a closing paren",
                Plain,
                "The rule holds (see above). Next sentence.",
                vec!["The rule holds (see above).", "Next sentence."],
            ),
            (
                "lines without a period are one run",
                SoftBreaks,
                "Rule one\nRule two\nRule three",
                vec!["Rule one\nRule two\nRule three"],
            ),
            (
                "soft break before a lower case word",
                SoftBreaks,
                "This rule applies to all\nfiles in the repo. Next one.",
                vec!["This rule applies to all\nfiles in the repo.", "Next one."],
            ),
            (
                "soft break before a capital",
                SoftBreaks,
                "This rule applies to all\nFiles in the repo. Next one.",
                vec!["This rule applies to all\nFiles in the repo.", "Next one."],
            ),
            (
                "Japanese full stop",
                Plain,
                "\u{3053}\u{308c}\u{306f}\u{30c6}\u{30b9}\u{30c8}\u{3067}\u{3059}\u{3002}\u{6b21}\u{306e}\u{6587}\u{3067}\u{3059}\u{3002}",
                vec![
                    "\u{3053}\u{308c}\u{306f}\u{30c6}\u{30b9}\u{30c8}\u{3067}\u{3059}\u{3002}",
                    "\u{6b21}\u{306e}\u{6587}\u{3067}\u{3059}\u{3002}",
                ],
            ),
            (
                "decimal number",
                Plain,
                "The value is 3.14. Next one.",
                vec!["The value is 3.14.", "Next one."],
            ),
            (
                "U.S. before a capital joins",
                Abbreviations,
                "The U.S. Army agreed. Next.",
                vec!["The U.S. Army agreed.", "Next."],
            ),
            (
                "U.S. before a lower case word",
                Plain,
                "In the U.S. it holds.",
                vec!["In the U.S. it holds."],
            ),
            (
                "No. before a digit and a lower case word later",
                Plain,
                "See No. 5 for details. Next.",
                vec!["See No. 5 for details.", "Next."],
            ),
            (
                "No. without a digit ends the sentence",
                Plain,
                "Answer: No. Then stop.",
                vec!["Answer: No.", "Then stop."],
            ),
            (
                "vs. before a lower case word",
                Plain,
                "Compare vs. the other. Next.",
                vec!["Compare vs. the other.", "Next."],
            ),
            (
                "modal words in capitals",
                Plain,
                "Tools MUST NOT run code. Tools SHOULD log. Never panic.",
                vec![
                    "Tools MUST NOT run code.",
                    "Tools SHOULD log.",
                    "Never panic.",
                ],
            ),
            (
                "url",
                Plain,
                "See https://example.com/a.b. Next one.",
                vec!["See https://example.com/a.b.", "Next one."],
            ),
            (
                "e.g., and i.e., in parens",
                Plain,
                "Use tools (e.g., Clippy) and flags (i.e., all of them). Next.",
                vec![
                    "Use tools (e.g., Clippy) and flags (i.e., all of them).",
                    "Next.",
                ],
            ),
            (
                "code span with a period inside",
                Code,
                "Run `a. B` first. Then stop.",
                vec!["Run `a. B` first.", "Then stop."],
            ),
            (
                "bold and italic words",
                Plain,
                "**Never** run code. *Always* check. Next.",
                vec!["**Never** run code.", "*Always* check.", "Next."],
            ),
            (
                "single capital letter ends the sentence",
                Plain,
                "See Option A. Then stop.",
                vec!["See Option A.", "Then stop."],
            ),
            (
                "bare list markers join",
                Abbreviations,
                "1. First item. 2. Second item.",
                vec!["1. First item.", "2. Second item."],
            ),
            (
                "fig. before a digit and a lower case word later",
                Plain,
                "See fig. 3 and e.g. the table. Done.",
                vec!["See fig. 3 and e.g. the table.", "Done."],
            ),
            (
                "two spaces",
                Plain,
                "Never run it.  Always check.",
                vec!["Never run it.", "Always check."],
            ),
            (
                "question and exclamation",
                Plain,
                "Is it ok? Yes! Fine.",
                vec!["Is it ok?", "Yes!", "Fine."],
            ),
            // Known gap: a person reads one sentence, the post-pass gives three.
            (
                "known gap: letters with periods after a colon",
                Plain,
                "Rules: A. B. C.",
                vec!["Rules: A.", "B.", "C."],
            ),
        ]
    }

    #[test]
    fn the_table_is_the_40_cases_of_spike_a() {
        assert_eq!(cases().len(), 40);
    }

    #[test]
    fn each_of_the_40_cases_gives_the_sentences_a_person_reads() {
        for (name, _, text, want) in cases() {
            assert_eq!(pieces(text, Rules::ALL), want, "{name}: {text:?}");
        }
    }

    #[test]
    fn a_case_shows_the_rule_it_names_and_no_other() {
        for (name, rule, text, want) in cases() {
            let all = pieces(text, Rules::ALL);
            assert_eq!(all, want, "{name}");
            if rule == Rule::Plain {
                // No rule changes the result: each one turned off alone gives it.
                for other in [
                    Rule::SoftBreaks,
                    Rule::Code,
                    Rule::Abbreviations,
                    Rule::Closing,
                ] {
                    assert_eq!(pieces(text, without(other)), all, "{name}: {other:?} fired");
                }
            } else {
                assert_ne!(
                    pieces(text, without(rule)),
                    all,
                    "{name}: {rule:?} did not change the result"
                );
                for other in [
                    Rule::SoftBreaks,
                    Rule::Code,
                    Rule::Abbreviations,
                    Rule::Closing,
                ] {
                    if other != rule {
                        assert_eq!(pieces(text, without(other)), all, "{name}: {other:?} fired");
                    }
                }
            }
        }
    }

    #[test]
    fn the_post_pass_off_is_the_plain_split_with_the_masks_off() {
        // With all four rules off, the base is the UAX #29 split.
        let off = Rules {
            soft_breaks: false,
            code: false,
            abbreviations: false,
            closing: false,
        };
        for (name, _, text, _) in cases() {
            assert_eq!(pieces(text, off), plain(text), "{name}");
        }
        // And the rules change 9 of the 40. The rest the plain split gets right
        // already (the spike counted 30 of 40 plain matches against 39 with the
        // post-pass, for the cases it had looked at).
        let changed = cases()
            .iter()
            .filter(|(_, _, t, _)| pieces(t, off) != pieces(t, Rules::ALL))
            .count();
        assert_eq!(changed, 9);
    }

    #[test]
    fn sentences_is_the_split_with_all_four_rules_on() {
        for (name, _, text, want) in cases() {
            let got: Vec<&str> = sentences(text).into_iter().map(|r| &text[r]).collect();
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn closing_markup_stays_with_the_sentence_it_ends() {
        let text = "**Lookup structure.** REC: store `range` and slice.";
        assert_eq!(
            pieces(text, Rules::ALL),
            ["**Lookup structure.**", "REC: store `range` and slice."]
        );
        assert_ne!(
            pieces(text, without(Rule::Closing)),
            pieces(text, Rules::ALL)
        );
        // Underscore and tilde too, and a run of several.
        assert_eq!(
            pieces("_Never run._ Next. ~~Old rule.~~ Last.", Rules::ALL),
            ["_Never run._", "Next.", "~~Old rule.~~", "Last."]
        );
        // A marker after a space opens the next sentence.
        assert_eq!(
            pieces("One. *Two.* Three.", Rules::ALL),
            ["One.", "*Two.*", "Three."]
        );
    }

    #[test]
    fn ms_is_not_an_abbreviation() {
        for list in [ABBREVIATIONS, BEFORE_DIGIT] {
            assert!(!list.contains(&"ms."), "ms. joins `930 ms. The rest`");
            assert!(!list.contains(&"etc."));
            assert!(!list.contains(&"a."));
        }
        assert_eq!(
            pieces("It took 930 ms. The rest was fast.", Rules::ALL),
            ["It took 930 ms.", "The rest was fast."]
        );
    }

    #[test]
    fn the_lists_are_lower_case_and_end_in_a_period() {
        for w in ABBREVIATIONS.iter().chain(BEFORE_DIGIT) {
            assert_eq!(*w, w.to_lowercase());
            assert!(w.ends_with('.'), "{w}");
            assert!(w.len() <= 8, "{w}");
        }
    }

    #[test]
    fn an_abbreviation_is_found_in_any_case_and_after_an_opening_mark() {
        assert_eq!(
            pieces("Ask DR. Who or (e.g. Mrs. Jones) now. Next.", Rules::ALL),
            ["Ask DR. Who or (e.g. Mrs. Jones) now.", "Next."]
        );
        // `no.` joins only before a digit.
        assert_eq!(
            pieces("The answer is no. 5 files changed. Next.", Rules::ALL),
            ["The answer is no. 5 files changed.", "Next."]
        );
        assert_eq!(
            pieces("It is vs. 5 files. Next.", Rules::ALL),
            ["It is vs. 5 files.", "Next."]
        );
    }

    #[test]
    fn a_word_that_is_no_end_joins_before_a_digit_only() {
        // UAX #29 keeps `No. 5 for` together only because a lower case word follows
        // the digit. With a period after the digit it splits, and the list joins.
        for (text, want) in [
            ("See No. 5. Next.", ["See No. 5.", "Next."]),
            ("See fig. 3. Next.", ["See fig. 3.", "Next."]),
            ("See Sec. 4. Next.", ["See Sec. 4.", "Next."]),
            ("See pp. 4. Next.", ["See pp. 4.", "Next."]),
        ] {
            assert_eq!(pieces(text, Rules::ALL), want, "{text}");
            assert_ne!(pieces(text, without(Rule::Abbreviations)), want, "{text}");
        }
        // Not before a letter: `no.` ends a sentence there.
        assert_eq!(
            pieces("The answer is no. Then stop.", Rules::ALL),
            ["The answer is no.", "Then stop."]
        );
    }

    #[test]
    fn an_empty_or_blank_text_has_no_sentence() {
        for t in ["", " ", "\n", " \t\r\n ", "``", "`"] {
            assert!(sentences(t).len() <= 1, "{t:?}");
        }
        assert!(sentences("").is_empty());
        assert!(sentences(" \t\r\n ").is_empty());
    }

    #[test]
    fn code_spans_pair_by_the_length_of_the_run() {
        // A double backtick closes with a double backtick, not a single one.
        assert_eq!(
            pieces("Run ``a ` b. C`` first. Then stop.", Rules::ALL),
            ["Run ``a ` b. C`` first.", "Then stop."]
        );
        // An unmatched run is plain text.
        assert_eq!(
            pieces("Use ` once. Then stop.", Rules::ALL),
            ["Use ` once.", "Then stop."]
        );
        // A span that starts a sentence still starts it.
        assert_eq!(
            pieces("Done. `Foo. Bar` is next.", Rules::ALL),
            ["Done.", "`Foo. Bar` is next."]
        );
        // Multi-byte text in a span.
        assert_eq!(
            pieces("Run `\u{e9}. B` now. Then stop.", Rules::ALL),
            ["Run `\u{e9}. B` now.", "Then stop."]
        );
    }

    /// Every range is a non-empty, trimmed, ordered range on char boundaries.
    fn check(text: &str) {
        let mut prev = 0;
        for r in sentences(text) {
            let s = text
                .get(r.clone())
                .unwrap_or_else(|| panic!("{r:?} in {text:?}"));
            assert!(!s.is_empty(), "empty range in {text:?}");
            assert_eq!(s, s.trim(), "untrimmed in {text:?}");
            assert!(r.start >= prev, "out of order in {text:?}");
            prev = r.end;
        }
    }

    #[test]
    fn ranges_are_trimmed_ordered_and_on_char_boundaries() {
        for (_, _, text, _) in cases() {
            check(text);
        }
        // Pseudo-random strings over a small alphabet of the awkward pieces.
        let alphabet = [
            ".", " ", "\n", "\r\n", "`", "``", "*", "**", "_", "~", "e.g.", "Mr.", "1.", "a", "B",
            "\u{e9}", "\u{3042}", "\u{3002}", "(", ")", "\"", "?", "!", "\u{a0}", "\u{2028}",
        ];
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..300 {
            let mut s = String::new();
            for _ in 0..40 {
                x = x
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                s.push_str(alphabet[(x >> 33) as usize % alphabet.len()]);
            }
            check(&s);
        }
    }

    #[test]
    fn two_runs_give_equal_output() {
        for (_, _, text, _) in cases() {
            assert_eq!(sentences(text), sentences(text));
        }
    }

    /// The steps for `text`, and a check that the ranges are in the text.
    fn work(text: &str) -> u64 {
        let mut w = 0;
        let r = split_counted(text, Rules::ALL, &mut w);
        assert!(r.iter().all(|r| text.get(r.clone()).is_some()));
        w
    }

    #[test]
    fn the_work_is_linear_on_hostile_text() {
        // Spike A's hostile inputs, at 512 KiB (the side cap), by steps and not by a
        // clock. Each is at most 8 steps a byte.
        let n = 512 * 1024;
        let rep = |unit: &str| unit.repeat(n / unit.len());
        // Backtick runs of every length once: no run has a partner, and a scan from
        // each run to the end would take about 1000 times the length.
        let mut distinct = String::new();
        let mut k = 1;
        while distinct.len() < n {
            distinct.push_str(&"`".repeat(k));
            distinct.push(' ');
            k += 1;
        }
        // Runs of increasing length, each twice: pairs that nest and overlap.
        let mut twice = String::new();
        let mut k = 1;
        while twice.len() < n {
            let run = "`".repeat(k);
            twice.push_str(&format!("{run} a. B {run} x. Y "));
            k += 1;
        }
        let inputs = [
            ("a", rep("a")),
            (".", rep(".")),
            ("a. ", rep("a. ")),
            ("newlines", rep("\n")),
            ("CJK", rep("\u{3042}\u{3002}")),
            ("close paren", rep("\").")),
            ("e.g.", rep("e.g. ")),
            ("1.", rep("1.")),
            ("backticks", rep("`")),
            ("backtick pairs", rep("`a`")),
            ("double backticks", rep("`` ` ")),
            ("stars", rep("*")),
            ("period then stars", rep(".**")),
            ("one long word and periods", rep("a.A")),
            ("distinct runs", distinct),
            ("nested pairs", twice),
        ];
        for (name, text) in &inputs {
            let w = work(text);
            assert!(
                w <= 8 * (text.len() as u64) + 64,
                "{name}: {w} steps for {} bytes",
                text.len()
            );
            // A count that stays 0 proves nothing: each byte is masked.
            assert!(
                w >= text.len() as u64,
                "{name}: {w} steps for {} bytes",
                text.len()
            );
        }
    }

    #[test]
    fn doubling_the_text_doubles_the_work() {
        let unit = "The tool MUST NOT run reviewed code, e.g. a build script. See `ADR 0012`.\nSecond line **ends.** Next one. ";
        let small = unit.repeat(2000);
        let big = unit.repeat(4000);
        let (a, b) = (work(&small), work(&big));
        assert!(b <= 2 * a + 64, "{a} steps, then {b} for twice the text");
        assert!(a > 0 && b > a, "{a} then {b}");
    }
}
