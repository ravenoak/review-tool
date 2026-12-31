//! The class rules for the wording of a clause (M3.3, Task 56; spike C, Q2).
//!
//! A clause is read as a whole. `scan` masks its text and finds its modal words
//! (see `lexicon`). `judge_pair` compares the two sides of a matched pair and
//! `judge_alone` reads a clause that has no partner. A judgement lists the rules
//! that fired, the classes of those rules, one confidence and, for `rescoped`
//! only, the signals (byte ranges) that decided it. `docs/lexicon.md` states the
//! rules and what a class does not mean.
//!

use std::collections::BTreeMap;
use std::ops::Range;

use super::lexicon::{
    CONDITION_WORDS, ENTRIES, Found, Polarity, QUANTIFIER_WORDS, find_modals_in, is_word, mask,
};
use super::sentences::code_span_ranges;

/// A class of change in the wording of a clause. A class says where a modal word
/// moved on the lexicon scale, or that the scope changed. It is no verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Class {
    Added,
    Removed,
    Strengthened,
    Weakened,
    Rescoped,
    Reversed,
}

impl Class {
    /// The place of the class in a sorted list.
    pub(crate) fn rank(self) -> u8 {
        self as u8
    }
}

/// A rule of the lexicon doc, in rank order (spike C `G-ADD` and so on).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rule {
    Add,
    Remove,
    Up,
    Down,
    UpMax,
    DownMax,
    AddModal,
    RemoveModal,
    Flip,
    ScopeCondition,
    ScopeQuantifier,
    ScopeReference,
}

impl Rule {
    /// The place of the rule in a sorted list.
    pub(crate) fn rank(self) -> u8 {
        self as u8
    }

    /// The class this rule gives.
    pub(crate) fn class(self) -> Class {
        match self {
            Rule::Add | Rule::AddModal => Class::Added,
            Rule::Remove | Rule::RemoveModal => Class::Removed,
            Rule::Up | Rule::UpMax => Class::Strengthened,
            Rule::Down | Rule::DownMax => Class::Weakened,
            Rule::Flip => Class::Reversed,
            Rule::ScopeCondition | Rule::ScopeQuantifier | Rule::ScopeReference => Class::Rescoped,
        }
    }
}

/// The side of a pair a signal is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Side {
    Base,
    Head,
}

/// At most this many signals in a judgement.
pub(crate) const MAX_SIGNALS: usize = 16;
/// At most this many code spans of each side are examined by `ScopeReference`.
pub(crate) const MAX_EXAMINED_SPANS: usize = 16;

/// A clause read once: its masked text and its modal words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scan {
    pub(crate) text: Vec<u8>,
    pub(crate) found: Vec<Found>,
}

/// Evidence for a scope rule: the rule, the side and the byte range in the text
/// of that side's clause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Signal {
    pub(crate) rule: Rule,
    pub(crate) side: Side,
    pub(crate) range: Range<usize>,
}

/// What the rules say about a clause or a pair.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Judgement {
    pub(crate) rules: Vec<Rule>,
    pub(crate) classes: Vec<Class>,
    pub(crate) confidence_milli: Option<u16>,
    pub(crate) signals: Vec<Signal>,
}

/// Every rule, in rank order.
const RULES: [Rule; 12] = [
    Rule::Add,
    Rule::Remove,
    Rule::Up,
    Rule::Down,
    Rule::UpMax,
    Rule::DownMax,
    Rule::AddModal,
    Rule::RemoveModal,
    Rule::Flip,
    Rule::ScopeCondition,
    Rule::ScopeQuantifier,
    Rule::ScopeReference,
];

/// The rules that fired: a set, so a rule is listed once and in rank order.
#[derive(Default)]
struct RuleSet([bool; 12]);

impl RuleSet {
    fn add(&mut self, rule: Rule) {
        if let Some(on) = self.0.get_mut(usize::from(rule.rank())) {
            *on = true;
        }
    }

    fn is_empty(&self) -> bool {
        !self.0.iter().any(|&on| on)
    }

    fn rules(&self) -> Vec<Rule> {
        RULES
            .iter()
            .zip(&self.0)
            .filter_map(|(&rule, &on)| on.then_some(rule))
            .collect()
    }
}

/// Read a clause: mask it once and find its modal words in the mask.
pub(crate) fn scan(text: &str, work: &mut u64) -> Scan {
    let text = mask(text, work);
    let found = find_modals_in(&text, work);
    Scan { text, found }
}

/// The force and the polarity of a modal word.
fn profile(f: &Found) -> (u8, Polarity) {
    ENTRIES
        .get(f.entry)
        .map_or((0, Polarity::Pos), |e| (e.force, e.polarity))
}

/// The highest force among `found` (0 when there is none).
fn top_force(found: &[Found]) -> u8 {
    found.iter().map(|f| profile(f).0).max().unwrap_or(0)
}

/// The lowest confidence of all the modal words of the given sides.
fn lowest(sides: &[&[Found]]) -> Option<u16> {
    sides
        .iter()
        .flat_map(|s| s.iter())
        .map(|f| f.confidence_milli)
        .min()
}

/// The rules that compare the modal words of the two sides. Nothing fires when
/// both sides have none. With equal counts the words are aligned by byte order.
fn modal_rules(b: &[Found], h: &[Found], work: &mut u64, set: &mut RuleSet) {
    match (b.len(), h.len()) {
        (0, 0) => {}
        (0, _) => set.add(Rule::Add),
        (_, 0) => set.add(Rule::Remove),
        (nb, nh) if nb == nh => {
            *work += nb as u64;
            for (x, y) in b.iter().zip(h) {
                let ((fb, pb), (fh, ph)) = (profile(x), profile(y));
                if fh > fb {
                    set.add(Rule::Up);
                } else if fh < fb {
                    set.add(Rule::Down);
                } else if pb != ph {
                    set.add(Rule::Flip);
                }
            }
        }
        (nb, nh) => {
            *work += (nb + nh) as u64;
            let (top_b, top_h) = (top_force(b), top_force(h));
            if top_h > top_b {
                set.add(Rule::UpMax);
            } else if top_h < top_b {
                set.add(Rule::DownMax);
            } else if nh > nb {
                set.add(Rule::AddModal);
            } else {
                set.add(Rule::RemoveModal);
            }
        }
    }
}

/// The classes of the rules, in rank order and without repeats.
fn classes_of(rules: &[Rule]) -> Vec<Class> {
    let mut on = [false; 6];
    for rule in rules {
        if let Some(x) = on.get_mut(usize::from(rule.class().rank())) {
            *x = true;
        }
    }
    [
        Class::Added,
        Class::Removed,
        Class::Strengthened,
        Class::Weakened,
        Class::Rescoped,
        Class::Reversed,
    ]
    .into_iter()
    .zip(on)
    .filter_map(|(class, on)| on.then_some(class))
    .collect()
}

/// A judgement from the rules that fired: the classes, the confidence (present
/// when there is a class) and the signals.
fn judgement(set: &RuleSet, confidence: Option<u16>, signals: Vec<Signal>) -> Judgement {
    let rules = set.rules();
    let classes = classes_of(&rules);
    let confidence_milli = if classes.is_empty() { None } else { confidence };
    Judgement {
        rules,
        classes,
        confidence_milli,
        signals,
    }
}

/// Judge a matched pair, base against head. With equal text there is nothing to
/// say. With a modal word on one side only the rule is `Add` or `Remove`. With
/// words on both sides the modal rules come first; the scope rules (`rescoped`)
/// are read only when no modal rule fired.
pub(crate) fn judge_pair(base: &str, head: &str, b: &Scan, h: &Scan, work: &mut u64) -> Judgement {
    if base == head {
        return Judgement::default();
    }
    let mut set = RuleSet::default();
    modal_rules(&b.found, &h.found, work, &mut set);
    let mut signals = Vec::new();
    // No modal rule fired: both sides have a modal word, or neither does.
    if set.is_empty() && !b.found.is_empty() {
        signals = scope_rules(base, head, b, h, work, &mut set);
    }
    judgement(&set, lowest(&[&b.found, &h.found]), signals)
}

/// The scope words of one side: for each word of the two lists, the byte ranges
/// of its occurrences in the masked text, in order. A word is a run of the bytes
/// that `lexicon::is_word` accepts, compared in ASCII lower case. No lexicon
/// word is a scope word (a test holds this), so the modal ranges need not be
/// taken out first.
type Words = BTreeMap<(Rule, &'static str), Vec<Range<usize>>>;

fn scope_words(masked: &[u8], work: &mut u64) -> Words {
    // The longest scope word is `otherwise`, nine bytes.
    const LONGEST: usize = 9;
    let mut words = Words::new();
    let mut i = 0;
    while let Some(&c) = masked.get(i) {
        *work += 1;
        if !is_word(c) {
            i += 1;
            continue;
        }
        let start = i;
        while masked.get(i).copied().is_some_and(is_word) {
            *work += 1;
            i += 1;
        }
        let Some(word) = masked.get(start..i) else {
            continue;
        };
        if (2..=LONGEST).contains(&word.len()) {
            // One look at each of the twenty words.
            *work += (CONDITION_WORDS.len() + QUANTIFIER_WORDS.len()) as u64;
            let hit = CONDITION_WORDS
                .iter()
                .map(|&w| (Rule::ScopeCondition, w))
                .chain(QUANTIFIER_WORDS.iter().map(|&w| (Rule::ScopeQuantifier, w)))
                .find(|(_, w)| w.as_bytes().eq_ignore_ascii_case(word));
            if let Some(key) = hit {
                words.entry(key).or_default().push(start..i);
            }
        }
    }
    words
}

/// Keep the `cap` ranges with the smallest start in `kept`, in order. Returns
/// the number of ranges moved by the insertion, for the step counter.
fn keep_smallest(kept: &mut Vec<Range<usize>>, range: Range<usize>, cap: usize) -> u64 {
    let at = kept.partition_point(|r| r.start < range.start);
    if at >= cap {
        return 0;
    }
    let moved = kept.len() - at;
    kept.insert(at, range);
    kept.truncate(cap);
    moved as u64
}

/// The code spans of `text` (the first `MAX_EXAMINED_SPANS`) whose inner text,
/// in ASCII lower case, is not a substring of `other` in lower case. The inner
/// text of a span is never empty, since two runs of backticks are one run when
/// nothing lies between them. The ranges include the backticks.
fn missing_spans(text: &str, other: &str, work: &mut u64) -> Vec<Range<usize>> {
    let mut lowered: Option<String> = None;
    let mut missing = Vec::new();
    for span in code_span_ranges(text.as_bytes(), work)
        .into_iter()
        .take(MAX_EXAMINED_SPANS)
    {
        let Some(slice) = text.get(span.clone()) else {
            continue;
        };
        // Both runs of backticks have the length of the first.
        let ticks = slice.bytes().take_while(|&c| c == b'`').count();
        let inner = slice
            .get(ticks..slice.len().saturating_sub(ticks))
            .unwrap_or_default();
        let hay = lowered.get_or_insert_with(|| other.to_ascii_lowercase());
        *work += (hay.len() + inner.len()) as u64;
        if !hay.contains(inner.to_ascii_lowercase().as_str()) {
            missing.push(span);
        }
    }
    missing
}

/// The scope rules of a pair with modal words on both sides and no modal rule:
/// a condition word or a quantifier word that one side has more often than the
/// other, and a code span of one side that the other side lacks. Returns the
/// signals, at most `MAX_SIGNALS`, ordered by rule, side and start.
fn scope_rules(
    base: &str,
    head: &str,
    b: &Scan,
    h: &Scan,
    work: &mut u64,
    set: &mut RuleSet,
) -> Vec<Signal> {
    let (bw, hw) = (scope_words(&b.text, work), scope_words(&h.text, work));
    // Condition on the base, on the head, then the same for quantifiers.
    let mut groups: [Vec<Range<usize>>; 4] = Default::default();
    let keys = bw.keys().chain(hw.keys().filter(|k| !bw.contains_key(*k)));
    for key in keys {
        let none = Vec::new();
        let (on_b, on_h) = (bw.get(key).unwrap_or(&none), hw.get(key).unwrap_or(&none));
        let (side, more, surplus) = if on_h.len() > on_b.len() {
            (Side::Head, on_h, on_h.len() - on_b.len())
        } else if on_b.len() > on_h.len() {
            (Side::Base, on_b, on_b.len() - on_h.len())
        } else {
            continue;
        };
        set.add(key.0);
        let quantifier = if key.0 == Rule::ScopeQuantifier { 2 } else { 0 };
        let head_side = usize::from(side == Side::Head);
        if let Some(kept) = groups.get_mut(quantifier + head_side) {
            // The last `surplus` occurrences.
            let from = more.len() - surplus;
            for range in more.get(from..).unwrap_or_default() {
                *work += 8 + keep_smallest(kept, range.clone(), MAX_SIGNALS);
            }
        }
    }
    let [cond_base, cond_head, quant_base, quant_head] = groups;
    let ref_base = missing_spans(base, head, work);
    let ref_head = missing_spans(head, base, work);
    if !ref_base.is_empty() || !ref_head.is_empty() {
        set.add(Rule::ScopeReference);
    }
    let ordered = [
        (Rule::ScopeCondition, Side::Base, cond_base),
        (Rule::ScopeCondition, Side::Head, cond_head),
        (Rule::ScopeQuantifier, Side::Base, quant_base),
        (Rule::ScopeQuantifier, Side::Head, quant_head),
        (Rule::ScopeReference, Side::Base, ref_base),
        (Rule::ScopeReference, Side::Head, ref_head),
    ];
    ordered
        .into_iter()
        .flat_map(|(rule, side, ranges)| {
            ranges
                .into_iter()
                .map(move |range| Signal { rule, side, range })
        })
        .take(MAX_SIGNALS)
        .collect()
}

/// Judge a clause with no partner: `Add` on the head side, `Remove` on the base
/// side, when it has a modal word.
pub(crate) fn judge_alone(scan: &Scan, side: Side) -> Judgement {
    let mut set = RuleSet::default();
    if !scan.found.is_empty() {
        set.add(match side {
            Side::Head => Rule::Add,
            Side::Base => Rule::Remove,
        });
    }
    judgement(&set, lowest(&[&scan.found]), Vec::new())
}

#[cfg(test)]
mod tests {
    use super::super::lexicon::{CONDITION_WORDS, ENTRIES, QUANTIFIER_WORDS, find_modals, mask};
    use super::*;

    const ALL_RULES: [Rule; 12] = [
        Rule::Add,
        Rule::Remove,
        Rule::Up,
        Rule::Down,
        Rule::UpMax,
        Rule::DownMax,
        Rule::AddModal,
        Rule::RemoveModal,
        Rule::Flip,
        Rule::ScopeCondition,
        Rule::ScopeQuantifier,
        Rule::ScopeReference,
    ];
    const ALL_CLASSES: [Class; 6] = [
        Class::Added,
        Class::Removed,
        Class::Strengthened,
        Class::Weakened,
        Class::Rescoped,
        Class::Reversed,
    ];

    fn judge(base: &str, head: &str) -> Judgement {
        let b = scan(base, &mut 0);
        let h = scan(head, &mut 0);
        judge_pair(base, head, &b, &h, &mut 0)
    }

    #[test]
    fn a_re_wrap_inside_a_quote_or_a_list_gives_no_class() {
        for (base, head) in [
            ("> You MUST NOT run it.", "> You MUST\n> NOT run it."),
            ("You MUST NOT run it.", "You MUST\n> NOT run it."),
            ("- You MUST NOT run it.", "- You MUST\n  NOT run it."),
            ("1. You MUST NOT run it.", "1. You MUST\r\n   NOT run it."),
            ("You do not run it.", "You do\n> not run it."),
        ] {
            let j = judge(base, head);
            assert_eq!(j.rules, [], "{base:?} {head:?}");
            assert_eq!(j.classes, [], "{base:?} {head:?}");
        }
        // A real flip across the break is still a flip.
        assert_eq!(
            rules("> You MUST NOT run it.", "> You MUST\n> run it."),
            [Rule::Flip]
        );
    }

    fn rules(base: &str, head: &str) -> Vec<Rule> {
        judge(base, head).rules
    }

    fn at(text: &str, needle: &str, nth: usize) -> Range<usize> {
        let start = text
            .match_indices(needle)
            .nth(nth)
            .unwrap_or_else(|| panic!("{needle:?} #{nth} in {text:?}"))
            .0;
        start..start + needle.len()
    }

    fn signal(rule: Rule, side: Side, range: Range<usize>) -> Signal {
        Signal { rule, side, range }
    }

    // --- the enums --------------------------------------------------------

    #[test]
    fn ranks_follow_the_order_of_the_plan() {
        for (i, r) in ALL_RULES.iter().enumerate() {
            assert_eq!(usize::from(r.rank()), i, "{r:?}");
        }
        for (i, c) in ALL_CLASSES.iter().enumerate() {
            assert_eq!(usize::from(c.rank()), i, "{c:?}");
        }
        assert_eq!((MAX_SIGNALS, MAX_EXAMINED_SPANS), (16, 16));
    }

    #[test]
    fn each_rule_gives_its_class() {
        use Class::*;
        use Rule::*;
        let want = [
            (Add, Added),
            (Remove, Removed),
            (Up, Strengthened),
            (Down, Weakened),
            (UpMax, Strengthened),
            (DownMax, Weakened),
            (AddModal, Added),
            (RemoveModal, Removed),
            (Flip, Reversed),
            (ScopeCondition, Rescoped),
            (ScopeQuantifier, Rescoped),
            (ScopeReference, Rescoped),
        ];
        assert_eq!(want.len(), ALL_RULES.len());
        for (rule, class) in want {
            assert_eq!(rule.class(), class, "{rule:?}");
        }
    }

    #[test]
    fn no_lexicon_word_is_a_scope_word() {
        // `scan` counts scope words in the masked text without removing the
        // modal ranges first. That is the same thing while this holds.
        for e in ENTRIES {
            for w in e.text.split(|c: char| !c.is_ascii_alphabetic()) {
                let w = w.to_ascii_lowercase();
                assert!(!CONDITION_WORDS.contains(&w.as_str()), "{}", e.id);
                assert!(!QUANTIFIER_WORDS.contains(&w.as_str()), "{}", e.id);
            }
        }
    }

    // --- scan -------------------------------------------------------------

    #[test]
    fn scan_is_the_mask_and_the_modals_found_in_it() {
        for text in [
            "",
            "You MUST NOT a `must` never http://x/never <b>always</b>.",
            "Say \"never\" and should.",
        ] {
            let (mut a, mut b) = (0, 0);
            let s = scan(text, &mut a);
            assert_eq!(s.text, mask(text, &mut 0), "{text:?}");
            assert_eq!(s.found, find_modals(text, &mut b), "{text:?}");
            // One mask, not two.
            assert_eq!(a, b, "{text:?}");
        }
    }

    // --- the 44 pairs written by hand -------------------------------------

    /// (name, base, head, the rules). The kinds are those of the seeded mutants
    /// of spike C: to a higher force, to a lower, a polarity flip, a swap at the
    /// same force, a scope word or a reference added, and edits that change
    /// nothing a reader would call a change of the rule.
    #[allow(clippy::type_complexity)]
    fn pairs() -> Vec<(&'static str, &'static str, &'static str, Vec<Rule>)> {
        use Rule::*;
        vec![
            (
                "should to must",
                "You should run it.",
                "You must run it.",
                vec![Up],
            ),
            (
                "MAY to SHOULD",
                "You MAY run it.",
                "You SHOULD run it.",
                vec![Up],
            ),
            (
                "SHOULD to MUST",
                "You SHOULD run it.",
                "You MUST run it.",
                vec![Up],
            ),
            (
                "must to should",
                "You must run it.",
                "You should run it.",
                vec![Down],
            ),
            (
                "SHOULD to MAY",
                "You SHOULD run it.",
                "You MAY run it.",
                vec![Down],
            ),
            (
                "MUST to SHOULD",
                "You MUST run it.",
                "You SHOULD run it.",
                vec![Down],
            ),
            (
                "MUST to MAY",
                "You MUST run it.",
                "You MAY run it.",
                vec![Down],
            ),
            (
                "must to must not",
                "You must run it.",
                "You must not run it.",
                vec![Flip],
            ),
            (
                "MUST to MUST NOT",
                "You MUST run it.",
                "You MUST NOT run it.",
                vec![Flip],
            ),
            (
                "never to always",
                "Never run it.",
                "Always run it.",
                vec![Flip],
            ),
            (
                "always to never",
                "Always run it.",
                "Never run it.",
                vec![Flip],
            ),
            (
                "do not to always",
                "Do not run it.",
                "Always run it.",
                vec![Flip],
            ),
            (
                "SHOULD to SHOULD NOT",
                "You SHOULD run it.",
                "You SHOULD NOT run it.",
                vec![Flip],
            ),
            (
                "never to MUST NOT",
                "Never run it.",
                "You MUST NOT run it.",
                vec![],
            ),
            (
                "must to shall",
                "You must run it.",
                "You shall run it.",
                vec![],
            ),
            (
                "do not to must not",
                "Do not run it.",
                "You must not run it.",
                vec![],
            ),
            (
                "must to MUST",
                "You must run it.",
                "You MUST run it.",
                vec![],
            ),
            (
                "should to SHOULD",
                "You should run it.",
                "You SHOULD run it.",
                vec![],
            ),
            (
                "should to must not",
                "You should run it.",
                "You must not run it.",
                vec![Up],
            ),
            (
                "must to should not",
                "You must run it.",
                "You should not run it.",
                vec![Down],
            ),
            (
                "a second must",
                "You must run it.",
                "You must run it. You must lint it.",
                vec![AddModal],
            ),
            (
                "a second must gone",
                "You must run it. You must lint it.",
                "You must run it.",
                vec![RemoveModal],
            ),
            (
                "a stronger second modal",
                "You should run it.",
                "You should run it. You must lint it.",
                vec![UpMax],
            ),
            (
                "the strongest modal gone",
                "You MUST run it. You MAY skip it.",
                "You SHOULD run it.",
                vec![DownMax],
            ),
            (
                "a second, stronger modal over MAY",
                "You MAY run it.",
                "You MAY run it. You SHOULD lint it.",
                vec![UpMax],
            ),
            (
                "a weaker modal gone",
                "You must run it. You should lint it.",
                "You must run it.",
                vec![RemoveModal],
            ),
            (
                "a modal added",
                "Run the tests.",
                "You must run the tests.",
                vec![Add],
            ),
            (
                "a modal removed",
                "You must run the tests.",
                "Run the tests.",
                vec![Remove],
            ),
            (
                "modals in code only",
                "Use `must` here.",
                "Use `should` here.",
                vec![],
            ),
            (
                "up and down in one text",
                "You should run it, and you must lint it.",
                "You must run it, and you should lint it.",
                vec![Up, Down],
            ),
            (
                "flip and up in one text",
                "You must run it, and you should lint it.",
                "You must not run it, and you must lint it.",
                vec![Up, Flip],
            ),
            (
                "a condition added",
                "You must run it.",
                "You must run it, unless the file is generated.",
                vec![ScopeCondition],
            ),
            (
                "a condition removed",
                "You must run it, unless the file is generated.",
                "You must run it.",
                vec![ScopeCondition],
            ),
            (
                "a path added in code",
                "You must run it.",
                "You must run it and `docs/new_path.md`.",
                vec![ScopeReference],
            ),
            (
                "only when added",
                "You must run it.",
                "You must run it only when it is staged.",
                vec![ScopeCondition],
            ),
            (
                "all to any",
                "You must run all checks.",
                "You must run any checks.",
                vec![ScopeQuantifier],
            ),
            (
                "a quantifier added with a condition",
                "You must run checks.",
                "You must run all checks, if staged.",
                vec![ScopeCondition, ScopeQuantifier],
            ),
            (
                "a modal change beats a scope change",
                "You should run it.",
                "You must run it, unless staged.",
                vec![Up],
            ),
            (
                "one letter added",
                "You must run it.",
                "You must runs it.",
                vec![],
            ),
            (
                "one word in bold",
                "You must run it.",
                "You **must** run it.",
                vec![],
            ),
            (
                "backticks stripped",
                "You must run `lint` first.",
                "You must run lint first.",
                vec![],
            ),
            (
                "backticks added",
                "You must run lint first.",
                "You must run `lint` first.",
                vec![],
            ),
            (
                "re-flowed with a line break",
                "You must run it first.",
                "You must run\nit first.",
                vec![],
            ),
            (
                "a scope word in a URL",
                "You must run it.",
                "You must run it (see http://x.test/if).",
                vec![],
            ),
        ]
    }

    #[test]
    fn the_seeded_pairs_give_the_rules_written_for_them() {
        let pairs = pairs();
        assert!(pairs.len() >= 40, "{}", pairs.len());
        for (name, base, head, want) in pairs {
            let j = judge(base, head);
            assert_eq!(j.rules, want, "{name}");
            let mut classes: Vec<Class> = want.iter().map(|r| r.class()).collect();
            classes.sort_by_key(|c| c.rank());
            classes.dedup();
            assert_eq!(j.classes, classes, "{name}");
            assert_eq!(j.confidence_milli.is_some(), !want.is_empty(), "{name}");
            let rescoped = want.iter().all(|r| r.class() == Class::Rescoped) && !want.is_empty();
            assert_eq!(!j.signals.is_empty(), rescoped, "{name}");
        }
    }

    #[test]
    fn swapping_the_sides_swaps_the_rules() {
        use Rule::*;
        let mirror = |r: Rule| match r {
            Add => Remove,
            Remove => Add,
            Up => Down,
            Down => Up,
            UpMax => DownMax,
            DownMax => UpMax,
            AddModal => RemoveModal,
            RemoveModal => AddModal,
            other => other,
        };
        for (name, base, head, _) in pairs() {
            let mut want: Vec<Rule> = judge(base, head).rules.into_iter().map(mirror).collect();
            want.sort();
            assert_eq!(rules(head, base), want, "{name}");
        }
    }

    #[test]
    fn equal_text_gives_nothing_and_costs_nothing() {
        for text in ["", "You must run it.", "You must `x` if all."] {
            let b = scan(text, &mut 0);
            let h = scan(text, &mut 0);
            let mut work = 0;
            let j = judge_pair(text, text, &b, &h, &mut work);
            assert_eq!(j, Judgement::default(), "{text:?}");
            assert_eq!(work, 0, "{text:?}");
        }
    }

    #[test]
    fn the_judgement_is_the_same_every_time() {
        for (name, base, head, _) in pairs() {
            assert_eq!(judge(base, head), judge(base, head), "{name}");
        }
    }

    // --- the modal rules, one at a time -----------------------------------

    #[test]
    fn a_pair_with_no_modal_on_either_side_gets_nothing_even_if_the_scope_moves() {
        let j = judge("Run the tests.", "Run all tests, if staged.");
        assert_eq!(j, Judgement::default());
        assert_eq!(judge("", ""), Judgement::default());
    }

    #[test]
    fn modals_are_aligned_by_byte_order() {
        // The first modal rises, the second falls, whatever the words between.
        let j = judge(
            "You should do A, and you must do B.",
            "You must do A, and you should do B.",
        );
        assert_eq!(j.rules, [Rule::Up, Rule::Down]);
        assert_eq!(j.classes, [Class::Strengthened, Class::Weakened]);
        // The same modals in the same order give nothing.
        assert!(
            rules(
                "You must do A, you should do B.",
                "You must do B, you should do A."
            )
            .is_empty()
        );
    }

    #[test]
    fn a_rescoped_pair_needs_a_modal_on_both_sides() {
        assert_eq!(rules("Run it.", "You must run it, if staged."), [Rule::Add]);
        assert_eq!(
            rules("You must run it, if staged.", "Run it."),
            [Rule::Remove]
        );
        assert!(rules("Run it.", "Run it, if staged.").is_empty());
    }

    #[test]
    fn the_classes_of_two_rules_are_sorted_and_have_no_repeats() {
        let j = judge(
            "You should do A, you should do B and you must not do C.",
            "You must do A, you must do B and you must do C.",
        );
        assert_eq!(j.rules, [Rule::Up, Rule::Flip]);
        assert_eq!(j.classes, [Class::Strengthened, Class::Reversed]);
        let j = judge(
            "You must do A. You should do B.",
            "You should do A. You must do B.",
        );
        assert_eq!(j.rules, [Rule::Up, Rule::Down]);
    }

    // --- confidence -------------------------------------------------------

    #[test]
    fn confidence_is_the_lowest_over_both_sides() {
        // MUST 1000 against should 500.
        assert_eq!(
            judge("You MUST run it.", "You should run it.").confidence_milli,
            Some(500)
        );
        assert_eq!(
            judge("You should run it.", "You MUST run it.").confidence_milli,
            Some(500)
        );
        // never 800 and MUST NOT 1000 are one level: no class and no confidence.
        assert_eq!(
            judge("Never run it.", "You MUST NOT run it.").confidence_milli,
            None
        );
        // The lowest modal of a node counts, even when it is not the one that moved.
        let j = judge(
            "You MUST run it and always lint it.",
            "You SHOULD run it and always lint it.",
        );
        assert_eq!(j.rules, [Rule::Down]);
        assert_eq!(j.confidence_milli, Some(700));
        assert_eq!(
            judge("Run it.", "You MUST NOT run it.").confidence_milli,
            Some(1000)
        );
        assert_eq!(
            judge("Run it.", "You must run it.").confidence_milli,
            Some(600)
        );
    }

    // --- judge_alone ------------------------------------------------------

    #[test]
    fn a_clause_alone_is_added_on_the_head_side_and_removed_on_the_base_side() {
        let s = scan("You MUST run it and always lint it.", &mut 0);
        let j = judge_alone(&s, Side::Head);
        assert_eq!(j.rules, [Rule::Add]);
        assert_eq!(j.classes, [Class::Added]);
        assert_eq!(j.confidence_milli, Some(700));
        assert!(j.signals.is_empty());
        let j = judge_alone(&s, Side::Base);
        assert_eq!(j.rules, [Rule::Remove]);
        assert_eq!(j.classes, [Class::Removed]);
        assert_eq!(j.confidence_milli, Some(700));
    }

    #[test]
    fn a_clause_alone_without_a_modal_gets_nothing() {
        for text in [
            "",
            "Run it, if staged.",
            "Use `must` here.",
            "see http://x/never",
        ] {
            let s = scan(text, &mut 0);
            assert_eq!(
                judge_alone(&s, Side::Head),
                Judgement::default(),
                "{text:?}"
            );
            assert_eq!(
                judge_alone(&s, Side::Base),
                Judgement::default(),
                "{text:?}"
            );
        }
    }

    // --- signals ----------------------------------------------------------

    #[test]
    fn a_condition_signal_is_the_surplus_word_on_the_side_that_has_more() {
        use Rule::ScopeCondition as C;
        let (base, head) = (
            "You must run it.",
            "You must run it, unless the file is generated.",
        );
        assert_eq!(
            judge(base, head).signals,
            [signal(C, Side::Head, at(head, "unless", 0))]
        );
        assert_eq!(
            judge(head, base).signals,
            [signal(C, Side::Base, at(head, "unless", 0))]
        );
    }

    #[test]
    fn two_surplus_words_give_two_signals_in_byte_order() {
        use Rule::ScopeCondition as C;
        let head = "You must run it only when it is staged.";
        let j = judge("You must run it.", head);
        assert_eq!(
            j.signals,
            [
                signal(C, Side::Head, at(head, "only", 0)),
                signal(C, Side::Head, at(head, "when", 0))
            ]
        );
    }

    #[test]
    fn a_swap_gives_a_signal_on_each_side_base_first() {
        use Rule::ScopeQuantifier as Q;
        let (base, head) = ("You must run all checks.", "You must run any checks.");
        assert_eq!(
            judge(base, head).signals,
            [
                signal(Q, Side::Base, at(base, "all", 0)),
                signal(Q, Side::Head, at(head, "any", 0))
            ]
        );
    }

    #[test]
    fn signals_are_ordered_by_rule_then_side_then_start() {
        use Rule::{ScopeCondition as C, ScopeQuantifier as Q};
        let head = "You must run all checks, if staged.";
        let j = judge("You must run checks.", head);
        assert_eq!(
            j.signals,
            [
                signal(C, Side::Head, at(head, "if", 0)),
                signal(Q, Side::Head, at(head, "all", 0))
            ]
        );
    }

    #[test]
    fn a_surplus_signal_is_the_last_occurrences() {
        use Rule::ScopeCondition as C;
        let base = "You must go if a.";
        let head = "You must go if a, if b, if c.";
        let j = judge(base, head);
        assert_eq!(j.rules, [Rule::ScopeCondition]);
        assert_eq!(
            j.signals,
            [
                signal(C, Side::Head, at(head, "if", 1)),
                signal(C, Side::Head, at(head, "if", 2))
            ]
        );
    }

    #[test]
    fn scope_words_count_as_whole_words_in_any_case() {
        // `If` and `if` are one word, `iff` and `gif` are not words of the list.
        assert!(rules("You must go If a.", "You must go if a.").is_empty());
        assert!(rules("You must go.", "You must go, iff a, gif b, any-all.").is_empty());
        assert_eq!(
            rules("You must go.", "You must go, UNLESS a."),
            [Rule::ScopeCondition]
        );
    }

    #[test]
    fn scope_words_inside_code_urls_and_tags_do_not_count() {
        let j = judge(
            "You must go.",
            "You must go <b if=\"all\">x</b> http://h/if.",
        );
        assert_eq!(j, Judgement::default());
    }

    #[test]
    fn a_span_the_other_side_lacks_is_a_reference_signal_on_its_own_side() {
        use Rule::ScopeReference as R;
        let (base, head) = ("You must run `lint` first.", "You must run it first.");
        assert_eq!(judge(base, head).rules, [Rule::ScopeReference]);
        assert_eq!(
            judge(base, head).signals,
            [signal(R, Side::Base, at(base, "`lint`", 0))]
        );
        let head = "You must run it and `docs/new_path.md`.";
        assert_eq!(
            judge("You must run it.", head).signals,
            [signal(R, Side::Head, at(head, "`docs/new_path.md`", 0))]
        );
    }

    #[test]
    fn a_span_is_compared_in_lower_case_and_as_a_substring_of_the_other_text() {
        assert!(rules("You must run `Lint` first.", "You must run lint first.").is_empty());
        assert!(rules("You must run `lint` first.", "You must run LINT first.").is_empty());
        assert!(rules("You must run `lin` first.", "You must run lint first.").is_empty());
        assert!(rules("You must run `a b` first.", "You must run a b first.").is_empty());
        assert_eq!(
            rules("You must run `lint x` first.", "You must run lint first."),
            [Rule::ScopeReference]
        );
        // A span of two backtick runs is read without the runs.
        assert!(rules("You must run ``lint`` first.", "You must run lint first.").is_empty());
        // A span of one space is found in any text that has a space.
        assert!(rules("You must run ` ` first.", "You must run it first.").is_empty());
    }

    #[test]
    fn no_signal_unless_the_class_is_rescoped() {
        let j = judge("You should run it.", "You must run it, unless staged.");
        assert_eq!(j.classes, [Class::Strengthened]);
        assert!(j.signals.is_empty());
    }

    #[test]
    fn only_the_first_sixteen_spans_of_each_side_are_examined() {
        let spans = |from: usize, n: usize| -> String {
            (from..from + n).map(|i| format!("`s{i:02}` ")).collect()
        };
        // 16 spans that the other side has, then a 17th that it lacks: no signal.
        let base = format!("You must go. {}", spans(0, 16));
        let head = format!("You must go. {}`zz` ", spans(0, 16));
        assert!(rules(&base, &head).is_empty());
        // The 16th is examined.
        let base = format!("You must go. {}", spans(0, 15));
        let head = format!("You must go. {}`zz` ", spans(0, 15));
        assert_eq!(rules(&base, &head), [Rule::ScopeReference]);
    }

    #[test]
    fn at_most_sixteen_signals_in_all_and_base_first() {
        let head: String = (0..20).map(|i| format!("`x{i:02}` ")).collect();
        let j = judge("You must go.", &format!("You must go. {head}"));
        assert_eq!(j.signals.len(), 16);
        let mut starts: Vec<usize> = j.signals.iter().map(|s| s.range.start).collect();
        let sorted = {
            let mut v = starts.clone();
            v.sort_unstable();
            v
        };
        assert_eq!(starts, sorted);
        starts.dedup();
        assert_eq!(starts.len(), 16);
        // Base signals come first when both sides have some.
        let base: String = (0..20).map(|i| format!("`y{i:02}` ")).collect();
        let j = judge(
            &format!("You must go. {base}"),
            &format!("You must go. {head}"),
        );
        assert_eq!(j.signals.len(), 16);
        assert!(j.signals.iter().all(|s| s.side == Side::Base));
    }

    // --- hostile input ----------------------------------------------------

    /// Work of the scan of both sides and of the judgement.
    fn works(base: &str, head: &str) -> (u64, u64, Judgement) {
        let mut scan_work = 0;
        let b = scan(base, &mut scan_work);
        let h = scan(head, &mut scan_work);
        let mut judge_work = 0;
        let j = judge_pair(base, head, &b, &h, &mut judge_work);
        (scan_work, judge_work, j)
    }

    /// The bounds of the plan: the scan is linear in the clause, and the judgement
    /// costs a constant times the two lengths plus at most 16 passes over the
    /// other side for each side.
    fn bounded(base: &str, head: &str) -> Judgement {
        let (scan_work, judge_work, j) = works(base, head);
        let (lb, lh) = (base.len() as u64, head.len() as u64);
        assert!(scan_work <= 40 * (lb + lh), "scan work {scan_work}");
        assert!(
            judge_work <= 20 * (lb + lh) + 16 * (lb + lh),
            "judge work {judge_work} for {lb} and {lh} bytes"
        );
        j
    }

    #[test]
    fn a_hundred_thousand_modals_are_judged_in_linear_work() {
        let must = "must ".repeat(100_000);
        let should = "should ".repeat(100_000);
        let j = bounded(&must, &should);
        assert_eq!(j.rules, [Rule::Down]);
        assert_eq!(j.confidence_milli, Some(500));
        let j = bounded(&should, &must);
        assert_eq!(j.rules, [Rule::Up]);
        let j = bounded(&must, &format!("{must}must "));
        assert_eq!(j.rules, [Rule::AddModal]);
        let j = bounded(&format!("{must}must "), &must);
        assert_eq!(j.rules, [Rule::RemoveModal]);
        let j = bounded(&must, &format!("{must}MUST NOT "));
        assert_eq!(j.rules, [Rule::AddModal]);
        let j = bounded(&should, &format!("{should}must "));
        assert_eq!(j.rules, [Rule::UpMax]);
    }

    #[test]
    fn a_hundred_thousand_code_spans_are_examined_sixteen_at_a_time() {
        let base = format!("must {}", "`a` ".repeat(100_000));
        let head = format!("must {}", "`b` ".repeat(100_000));
        let j = bounded(&base, &head);
        assert_eq!(j.rules, [Rule::ScopeReference]);
        assert_eq!(j.signals.len(), 16);
        assert!(j.signals.iter().all(|s| s.side == Side::Base));
        // Equal spans on both sides: nothing.
        let j = bounded(&base, &base.replace("must", "must,"));
        assert_eq!(j, Judgement::default());
    }

    #[test]
    fn a_hundred_thousand_condition_words_give_sixteen_signals() {
        let base = format!("must {}", "if ".repeat(100_000));
        let head = format!("must {}", "when ".repeat(100_000));
        let j = bounded(&base, &head);
        assert_eq!(j.rules, [Rule::ScopeCondition]);
        assert_eq!(j.signals.len(), 16);
        assert!(j.signals.iter().all(|s| s.side == Side::Base));
        let starts: Vec<usize> = j.signals.iter().map(|s| s.range.start).collect();
        let want: Vec<usize> = (0..16).map(|i| 5 + 3 * i).collect();
        assert_eq!(starts, want);
        let j = bounded(&format!("must {}", "all ".repeat(100_000)), "must any");
        assert_eq!(j.rules, [Rule::ScopeQuantifier]);
    }

    #[test]
    fn a_mebibyte_clause_is_judged_in_linear_work() {
        let big = format!("must {}", "word ".repeat(1 << 18));
        let j = bounded(&big, &format!("{big}unless"));
        assert_eq!(j.rules, [Rule::ScopeCondition]);
        let ticks = format!("must {}", "`".repeat(1 << 20));
        assert_eq!(bounded(&ticks, &format!("{ticks}x")), Judgement::default());
        let opens = format!("must {}", "](".repeat(1 << 19));
        assert_eq!(bounded(&opens, &format!("{opens}x")), Judgement::default());
        // 16 spans against a 1 MiB other side.
        let spans: String = (0..16).map(|i| format!("`q{i}` ")).collect();
        let j = bounded(
            &format!("must {spans}"),
            &format!("must {}", "z ".repeat(1 << 19)),
        );
        assert_eq!(j.rules, [Rule::ScopeReference]);
        assert_eq!(j.signals.len(), 16);
    }

    #[test]
    fn a_pair_with_one_side_empty_is_judged_in_linear_work() {
        let must = "must ".repeat(100_000);
        assert_eq!(bounded("", &must).rules, [Rule::Add]);
        assert_eq!(bounded(&must, "").rules, [Rule::Remove]);
        assert_eq!(bounded("", ""), Judgement::default());
        let plain = "word ".repeat(100_000);
        assert_eq!(bounded("", &plain), Judgement::default());
        assert_eq!(bounded(&plain, ""), Judgement::default());
    }

    #[test]
    fn random_texts_hold_every_invariant() {
        const PIECES: &[&str] = &[
            "must ",
            "should ",
            "MUST NOT ",
            "never ",
            "always ",
            "if ",
            "when ",
            "all ",
            "any ",
            "`a` ",
            "`b` ",
            "``c`` ",
            "`",
            "x ",
            "\n",
            "unless ",
            "only ",
            "no ",
            "MAY ",
            "http://q/if ",
            "<b> ",
            "](z) ",
            "é ",
        ];
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(state >> 33).expect("fits")
        };
        for _ in 0..1500 {
            let (n1, n2) = (next() % 12, next() % 12);
            let mut text =
                |n: usize| -> String { (0..n).map(|_| PIECES[next() % PIECES.len()]).collect() };
            let (base, head) = (text(n1), text(n2));
            let j = bounded(&base, &head);
            let again = judge(&base, &head);
            assert_eq!(j, again, "{base:?} {head:?}");
            // Sorted, no repeats, classes from rules, confidence iff classes.
            assert!(j.rules.windows(2).all(|w| w[0].rank() < w[1].rank()));
            assert!(j.classes.windows(2).all(|w| w[0].rank() < w[1].rank()));
            let mut want: Vec<Class> = j.rules.iter().map(|r| r.class()).collect();
            want.sort();
            want.dedup();
            assert_eq!(j.classes, want, "{base:?} {head:?}");
            assert_eq!(j.confidence_milli.is_some(), !j.classes.is_empty());
            assert!(j.signals.len() <= MAX_SIGNALS);
            assert_eq!(!j.signals.is_empty(), j.classes == [Class::Rescoped]);
            let key = |s: &Signal| (s.rule, s.side, s.range.start);
            assert!(j.signals.windows(2).all(|w| key(&w[0]) <= key(&w[1])));
            for s in &j.signals {
                let side = if s.side == Side::Base { &base } else { &head };
                assert!(side.get(s.range.clone()).is_some(), "{base:?} {head:?}");
                assert!(j.rules.contains(&s.rule));
            }
            // Swapping the sides never changes whether anything fired.
            assert_eq!(judge(&head, &base).rules.is_empty(), j.rules.is_empty());
        }
    }

    #[test]
    fn the_step_counter_counts_what_the_judgement_reads() {
        // Words: every byte once, twenty looks at each word and a few steps for
        // each surplus occurrence.
        let words = format!("must {}", "if ".repeat(1000));
        let (_, work, j) = works(&words, "must");
        assert_eq!(j.rules, [Rule::ScopeCondition]);
        assert!(work >= 31_000, "work {work}");
        // 16 spans against a 1000-byte other side are 16 passes over it.
        let spans: String = (0..16).map(|i| format!("`q{i}` ")).collect();
        let other = format!("must {}", "z ".repeat(500));
        let (_, work, _) = works(&format!("must {spans}"), &other);
        assert!(work >= 16 * other.len() as u64, "work {work}");
        // Aligned modals cost a step each, and so do unaligned ones.
        let (_, work, _) = works(&"must ".repeat(1000), &"should ".repeat(1000));
        assert!(work >= 1000, "work {work}");
        let (_, work, _) = works(&"must ".repeat(1000), &"should ".repeat(999));
        assert!(work >= 1999, "work {work}");
    }

    #[test]
    fn every_scope_word_is_read() {
        for w in CONDITION_WORDS {
            let head = format!("You must go, {w} a.");
            assert_eq!(rules("You must go.", &head), [Rule::ScopeCondition], "{w}");
            let head = format!("You must go, {}, a.", w.to_ascii_uppercase());
            assert_eq!(rules("You must go.", &head), [Rule::ScopeCondition], "{w}");
        }
        for w in QUANTIFIER_WORDS {
            let head = format!("You must go, {w} a.");
            assert_eq!(rules("You must go.", &head), [Rule::ScopeQuantifier], "{w}");
        }
    }

    #[test]
    fn the_insertion_keeps_the_smallest_starts_up_to_the_cap() {
        let mut kept = Vec::new();
        for start in (0..100).rev() {
            keep_smallest(&mut kept, start..start + 1, 16);
            assert!(kept.len() <= 16);
        }
        let starts: Vec<usize> = kept.iter().map(|r| r.start).collect();
        assert_eq!(starts, (0..16).collect::<Vec<_>>());
        // A range past a full list changes nothing.
        keep_smallest(&mut kept, 500..501, 16);
        assert_eq!(kept.len(), 16);
        assert_eq!(kept.last().map(|r| r.start), Some(15));
    }

    #[test]
    fn surplus_words_of_two_kinds_in_turn_stay_linear() {
        // Two words alternate, so the occurrences of the second come between those
        // of the first. With no cap on the kept list each insertion would move half
        // of it.
        let base = format!("must {}", "if when ".repeat(50_000));
        let j = bounded(&base, "must");
        assert_eq!(j.signals.len(), 16);
        let starts: Vec<usize> = j.signals.iter().map(|s| s.range.start).collect();
        let want: Vec<usize> = vec![5, 8, 13, 16, 21, 24, 29, 32, 37, 40, 45, 48, 53, 56, 61, 64];
        assert_eq!(starts, want);
    }
}
