//! `whitespace_only` for a Rust hunk (ADR 0023, R63).
//!
//! A hunk is whitespace-only if the tokens that touch its old byte range equal
//! the tokens that touch its new byte range: the same number, and each pair has
//! the same kind, the same bits and the same bytes. The tokens come from
//! `facts::extract`. Nothing here parses, and nothing allocates for a token.
//!
//! The bits are "inside a macro token tree" and "no byte between this token and
//! the previous one". The second is set for every token, not only in a macro:
//! rustc lexes each run of non-whitespace bytes on its own and tree-sitter
//! splits tokens more finely, so removing a space can glue two grammar tokens
//! into one rustc token (`1as`, `x <-1`, `return"x"`). Equal bytes, kinds and
//! adjacency give the same runs of non-whitespace bytes, so the same rustc
//! tokens. The cost is recall: `a+b` to `a + b` is not whitespace-only.
//!
//! Equality is on exact bytes. A whole-file conversion from LF to CRLF changes
//! the bytes of every line comment (a `//` token ends with `\r`), so rule C of
//! the spike, which reads `\r\n` as `\n` inside a token, is not taken (ADR 0011,
//! ADR 0023).

use std::ops::Range;

use super::facts::{SideFacts, Tok};
use crate::linediff::LineHunk;

/// The byte offset of each line of `src`. A line ends after `\n`, and a last line
/// without one counts. This is the line notion of `linediff`.
pub(crate) fn line_starts(src: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    if src.is_empty() {
        return out;
    }
    out.push(0);
    for (i, &b) in src.iter().enumerate() {
        // A newline at the very end starts no line.
        if b == b'\n' && i + 1 < src.len() {
            out.push(u32::try_from(i + 1).unwrap_or(u32::MAX));
        }
    }
    out
}

/// The bytes of the lines `first..first + count`. The range is empty when
/// `count` is 0, at the start of line `first`. Every bound is clamped to `len`,
/// so no input panics.
pub(crate) fn byte_range(starts: &[u32], len: usize, first: usize, count: usize) -> Range<usize> {
    let at = |line: usize| {
        starts
            .get(line)
            .map_or(len, |&s| usize::try_from(s).unwrap_or(len).min(len))
    };
    let start = at(first);
    if count == 0 {
        return start..start;
    }
    // `max` keeps the range from running backwards on a list that is not sorted.
    start..at(first.saturating_add(count)).max(start)
}

/// The tokens that touch `range`: those that end after it starts and start
/// before it ends. A token that straddles an edge is in, whole. An empty range
/// touches none. `tokens` is sorted and disjoint, so two binary searches find
/// the slice.
fn touching<'a>(tokens: &'a [Tok], range: &Range<usize>) -> &'a [Tok] {
    if range.start >= range.end {
        return &[];
    }
    let from = tokens.partition_point(|t| (t.end as usize) <= range.start);
    let rest = tokens.get(from..).unwrap_or(&[]);
    let n = rest.partition_point(|t| (t.start as usize) < range.end);
    rest.get(..n).unwrap_or(&[])
}

/// The exact bytes of a token, or `None` if it lies outside the source.
fn bytes<'a>(src: &'a [u8], t: &Tok) -> Option<&'a [u8]> {
    src.get(t.start as usize..t.end as usize)
}

/// R63: are the tokens that touch the old range of `h` equal to the tokens that
/// touch its new range? Equal means the same number, and for each pair the same
/// kind, bits (macro and adjacency) and exact bytes. `false` when either side
/// has no tokens, which includes a side with a shebang off byte 0.
///
/// A proof that two texts have the same Rust tokens: rustc lexes each run of
/// non-whitespace bytes on its own, and equal bytes, kinds and adjacency mean the
/// same runs up to the whitespace between them. Spacing changes between
/// adjacent tokens (`a:u8` to `a: u8`) are therefore not labeled, a loss of
/// recall in the safe direction.
///
/// The label means "same tokens" (ADR 0011), not "same behavior". Layout can
/// change a value without changing a token: `column!()` after a re-indent,
/// `line!()` in a call that is broken over two lines, and every `line!()`, panic
/// location and span after an inserted line. ADR 0023 ("What the label does not
/// mean") records the decision.
///
/// The work is linear in the tokens in the two ranges, and nothing is allocated.
/// A `GAP` token is a token like any other here.
pub(crate) fn whitespace_only(
    old: &SideFacts,
    old_src: &[u8],
    old_starts: &[u32],
    new: &SideFacts,
    new_src: &[u8],
    new_starts: &[u32],
    h: &LineHunk,
) -> bool {
    let (Some(old_toks), Some(new_toks)) = (&old.tokens, &new.tokens) else {
        return false;
    };
    let old_range = byte_range(old_starts, old_src.len(), h.old_start, h.old_len);
    let new_range = byte_range(new_starts, new_src.len(), h.new_start, h.new_len);
    let (a, b) = (
        touching(old_toks, &old_range),
        touching(new_toks, &new_range),
    );
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.kind == y.kind
                && x.bits == y.bits
                && matches!((bytes(old_src, x), bytes(new_src, y)), (Some(p), Some(q)) if p == q)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linediff::{diff_lines, line_count, lines};
    use crate::model::facts::{self, GAP, Tok};
    use crate::model::language::Language;
    use crate::parse::{Limits, Parsers, Verdict};

    /// One side of a pair: its bytes, facts and line starts.
    struct Side {
        src: Vec<u8>,
        facts: SideFacts,
        starts: Vec<u32>,
    }

    /// The facts of `src`, or `None` if it does not parse clean.
    fn side(parsers: &mut Parsers, lang: Language, src: &[u8]) -> Option<Side> {
        let (v, _, r) = parsers.parse_with(lang, src, Limits::DEFAULT, |t| {
            facts::extract(lang, t, src, facts::walk_cap(src.len()))
        });
        if v != Verdict::Clean {
            return None;
        }
        Some(Side {
            src: src.to_vec(),
            facts: r.flatten()?,
            starts: line_starts(src),
        })
    }

    fn judge(old: &Side, new: &Side, h: &LineHunk) -> bool {
        whitespace_only(
            &old.facts,
            &old.src,
            &old.starts,
            &new.facts,
            &new.src,
            &new.starts,
            h,
        )
    }

    /// The answer for each hunk of the real line diff of two Rust texts that
    /// parse clean.
    fn per_hunk(old: &str, new: &str) -> Vec<bool> {
        let mut p = Parsers::new();
        let o = side(&mut p, Language::Rust, old.as_bytes())
            .unwrap_or_else(|| panic!("old does not parse clean: {old:?}"));
        let n = side(&mut p, Language::Rust, new.as_bytes())
            .unwrap_or_else(|| panic!("new does not parse clean: {new:?}"));
        diff_lines(old.as_bytes(), new.as_bytes())
            .iter()
            .map(|h| judge(&o, &n, h))
            .collect()
    }

    /// Real text pairs, the real line diff and the real facts. The answer is
    /// asserted for each hunk, in order.
    #[test]
    fn whitespace_only_table() {
        // A comment, so a CRLF conversion changes the bytes of a token.
        let crlf_old = "fn f() {\n    // note\n    let x = 1;\n}\n";
        let crlf_new = "fn f() {\r\n    // note\r\n    let x = 1;\r\n}\r\n";
        let cases: &[(&str, &str, &str, &[bool])] = &[
            (
                "re-indent",
                "fn f() {\nlet x = 1;\nlet y = 2;\n}\n",
                "fn f() {\n    let x = 1;\n    let y = 2;\n}\n",
                &[true],
            ),
            (
                "blank lines added",
                "fn a() {}\nfn b() {}\n",
                "fn a() {}\n\n\nfn b() {}\n",
                &[true],
            ),
            (
                "blank lines removed",
                "fn a() {}\n\n\nfn b() {}\n",
                "fn a() {}\nfn b() {}\n",
                &[true],
            ),
            (
                "trailing blanks",
                "fn a() {}\nfn b() {}\n",
                "fn a() {}   \nfn b() {}\t\n",
                &[true],
            ),
            (
                "blank lines at the end",
                "fn a() {}\n",
                "fn a() {}\n\n\n",
                &[true],
            ),
            (
                "tabs for spaces",
                "fn f() {\n    let x = 1;\n}\n",
                "fn f() {\n\tlet x = 1;\n}\n",
                &[true],
            ),
            (
                "a line broken between two tokens",
                "fn f() { let x = 1; }\n",
                "fn f() {\n    let x = 1;\n}\n",
                &[true],
            ),
            (
                "a line joined between two tokens",
                "fn f() {\n    let x =\n        1;\n}\n",
                "fn f() {\n    let x = 1;\n}\n",
                &[true],
            ),
            (
                "a b to ab",
                "fn f(x: impl Tr) {}\n",
                "fn f(x: implTr) {}\n",
                &[false],
            ),
            // Corrected for G1 to G4: the adjacency bit is set for every token, so
            // a space between two adjacent tokens is not layout even outside a
            // macro. This costs recall, in the safe direction.
            (
                "a+b to a + b outside a macro",
                "fn f() {\n    let x = a+b;\n}\n",
                "fn f() {\n    let x = a + b;\n}\n",
                &[false],
            ),
            (
                "a:u8 to a: u8 outside a macro",
                "fn f(a:u8) {}\n",
                "fn f(a: u8) {}\n",
                &[false],
            ),
            (
                "a space between two tokens that were already apart",
                "fn f() {\n    let x = a + b;\n}\n",
                "fn f() {\n    let x = a  +  b;\n}\n",
                &[true],
            ),
            (
                "a+b to a + b inside a macro",
                "fn f() {\n    m!(a+b);\n}\n",
                "fn f() {\n    m!(a + b);\n}\n",
                &[false],
            ),
            (
                "a + b to a+b inside a macro",
                "fn f() {\n    m!(a + b);\n}\n",
                "fn f() {\n    m!(a+b);\n}\n",
                &[false],
            ),
            (
                "a space added between two macro tokens",
                "fn f() {\n    m!(a +b);\n}\n",
                "fn f() {\n    m!(a + b);\n}\n",
                &[false],
            ),
            (
                "a space added after a comma in an attribute",
                "#[derive(Debug,Clone)]\nstruct S;\n",
                "#[derive(Debug, Clone)]\nstruct S;\n",
                &[false],
            ),
            (
                "the same space change between macro tokens that were already apart",
                "fn f() {\n    m!(a + b);\n}\n",
                "fn f() {\n    m!(a  +  b);\n}\n",
                &[true],
            ),
            (
                "a blank line inserted in a string",
                "fn f() {\n    let s = \"a\nb\";\n}\n",
                "fn f() {\n    let s = \"a\n\nb\";\n}\n",
                &[false],
            ),
            (
                "a blank line inserted in a raw string",
                "fn f() {\n    let s = r#\"a\nb\"#;\n}\n",
                "fn f() {\n    let s = r#\"a\n\nb\"#;\n}\n",
                &[false],
            ),
            (
                "a blank line after the start of a block comment",
                "fn f() {\n    /*\n    x */\n}\n",
                "fn f() {\n    /*\n\n    x */\n}\n",
                &[false],
            ),
            (
                "a newline after /* on one line",
                "fn f() {\n    /* x */\n}\n",
                "fn f() {\n    /*\n x */\n}\n",
                &[false],
            ),
            (
                "a backslash and a newline inside a string",
                "fn f() {\n    let s = \"ab\";\n}\n",
                "fn f() {\n    let s = \"a\\\nb\";\n}\n",
                &[false],
            ),
            (
                "a line joined into a line comment",
                "fn f() {\n    // note\n    g();\n}\n",
                "fn f() {\n    // note g();\n}\n",
                &[false],
            ),
            (
                "a comment's text changed",
                "fn f() {\n    // one\n}\n",
                "fn f() {\n    // two\n}\n",
                &[false],
            ),
            // Rule C of the spike (read `\r\n` as `\n` inside a token) is not
            // taken: the bytes are compared exactly (ADR 0011, ADR 0023). The
            // `\r` that ends the `// note` token under CRLF makes it a different
            // token, so the one hunk of a whole-file conversion is not
            // whitespace-only. The same file without a comment would be.
            ("LF to CRLF for a whole file", crlf_old, crlf_new, &[false]),
            // The diff keeps the blank line as the common line between the two
            // hunks. The `}` that ends the first line moves into the second.
            (
                "a token moved to the neighbouring hunk",
                "fn f() { a(); }\n\nfn g() {}\n",
                "fn f() { a();\n\n} fn g() {}\n",
                &[false, false],
            ),
            (
                "a statement inserted (an empty old range)",
                "fn f() {\n}\n",
                "fn f() {\n    g();\n}\n",
                &[false],
            ),
            (
                "a statement deleted (an empty new range)",
                "fn f() {\n    g();\n}\n",
                "fn f() {\n}\n",
                &[false],
            ),
            // `'` and an identifier are two leaves of one `lifetime` or `label`
            // node, and rustc reads `'a` as one token. A space between them is
            // not layout (F1 of the M1.4 review): rustc rejects the result.
            (
                "a space inside a lifetime",
                "fn f<'a>(x: &'a u8) -> &'a u8 {\n    x\n}\n",
                "fn f<' a>(x: &' a u8) -> &' a u8 {\n    x\n}\n",
                &[false],
            ),
            (
                "a space inside a loop label",
                "fn f() {\n    'o: loop { break 'o; }\n}\n",
                "fn f() {\n    ' o: loop { break ' o; }\n}\n",
                &[false],
            ),
            (
                "a space inside a labeled block",
                "fn f() -> u8 {\n    let x = 'a: { 1 };\n    x\n}\n",
                "fn f() -> u8 {\n    let x = ' a: { 1 };\n    x\n}\n",
                &[false],
            ),
            (
                "a space inside a label that a break names, in a labeled block",
                "fn f() {\n    'a: { break 'a; }\n}\n",
                "fn f() {\n    ' a: { break ' a; }\n}\n",
                &[false],
            ),
            (
                "a space inside the lifetime of a for<..> bound",
                "fn f(g: impl for<'a> Fn(&'a u8)) {}\n",
                "fn f(g: impl for<' a> Fn(&' a u8)) {}\n",
                &[false],
            ),
        ];
        for (name, old, new, want) in cases {
            assert_eq!(&per_hunk(old, new), want, "{name}");
        }
    }

    /// The answer for each hunk, or `None` if either text does not parse clean
    /// (a pair that rustc would also refuse, and no label either way).
    fn try_per_hunk(old: &str, new: &str) -> Option<Vec<bool>> {
        let mut p = Parsers::new();
        let o = side(&mut p, Language::Rust, old.as_bytes())?;
        let n = side(&mut p, Language::Rust, new.as_bytes())?;
        Some(
            diff_lines(old.as_bytes(), new.as_bytes())
                .iter()
                .map(|h| judge(&o, &n, h))
                .collect(),
        )
    }

    /// The sweep of F1: every named node of tree-sitter-rust 0.24.2 that has more
    /// than one leaf and that rustc lexes as one token, or reads only if its
    /// parts touch, as `grammar.json` and `node-types.json` list them. Each row is
    /// (node kind, verdict, text, the same text with a space added inside the
    /// node, the answer for that one hunk).
    ///
    /// * `atomic`: rustc reads the node as one token (or as parts that must
    ///   touch). The space must never give `whitespace_only`. The answer is
    ///   `Some(false)` (both parse, the bytes differ) or `None` (the grammar
    ///   refuses the spaced text, so no label).
    /// * `tolerant`: rustc accepts the spaced text (checked against rustc 1.100.1
    ///   with `--emit=metadata`). Its lexer glues adjacent punctuation such as
    ///   `>>`, `&&` and `||` and its parser splits them again, so both spellings
    ///   compile. The adjacency bit is set for every token (G1 to G4 of the M1.4
    ///   re-review), so the space changes the bits and the answer is
    ///   `Some(false)`: a miss, which errs toward more attention. Before that
    ///   rule the answer was `Some(true)` where the grammar parsed both texts to
    ///   the same leaf kinds. This is the recall that the rule costs.
    ///
    /// Single-leaf nodes (`identifier` with `r#`, `integer_literal` with its
    /// suffix, `float_literal`, `shebang`, `metavariable`) are one token of the
    /// grammar, so their bytes are compared exactly. Inside a `token_*` node the
    /// bare `'` and `$` are covered by the adjacency bit (ADR 0023, rule B).
    #[test]
    fn every_multi_leaf_lexical_node_is_atomic_or_whitespace_tolerant() {
        const ATOMIC: &str = "atomic";
        const TOLERANT: &str = "tolerant";
        type Row = (
            &'static str,
            &'static str,
            &'static str,
            &'static str,
            Option<bool>,
        );
        let rows: &[Row] = &[
            // ---- atomic: one token in rustc ----
            (
                "lifetime",
                ATOMIC,
                "fn f<'a>(x: &'a u8) {}\n",
                "fn f<' a>(x: &' a u8) {}\n",
                Some(false),
            ),
            (
                "label (loop)",
                ATOMIC,
                "fn f() {\n    'o: loop { break 'o; }\n}\n",
                "fn f() {\n    ' o: loop { break ' o; }\n}\n",
                Some(false),
            ),
            (
                "label (block)",
                ATOMIC,
                "fn f() {\n    'a: { break 'a; }\n}\n",
                "fn f() {\n    ' a: { break ' a; }\n}\n",
                Some(false),
            ),
            (
                "`'` in a token tree",
                ATOMIC,
                "fn f() {\n    m!('a);\n}\n",
                "fn f() {\n    m!(' a);\n}\n",
                Some(false),
            ),
            (
                "`$` in a token tree",
                ATOMIC,
                "macro_rules! m {\n    () => { $x + 1 };\n}\n",
                "macro_rules! m {\n    () => { $ x + 1 };\n}\n",
                None,
            ),
            (
                "char_literal",
                ATOMIC,
                "fn f() {\n    let _c = 'a';\n}\n",
                "fn f() {\n    let _c = ' a';\n}\n",
                None,
            ),
            (
                "string_literal",
                ATOMIC,
                "fn f() {\n    let _s = \"a b\";\n}\n",
                "fn f() {\n    let _s = \"a  b\";\n}\n",
                Some(false),
            ),
            (
                "escape_sequence",
                ATOMIC,
                "fn f() {\n    let _s = \"\\u{41}\";\n}\n",
                "fn f() {\n    let _s = \"\\u{ 41}\";\n}\n",
                None,
            ),
            (
                "raw_string_literal",
                ATOMIC,
                "fn f() {\n    let _s = r#\"a b\"#;\n}\n",
                "fn f() {\n    let _s = r#\"a  b\"#;\n}\n",
                Some(false),
            ),
            (
                "line_comment with a doc marker",
                ATOMIC,
                "/// d\nfn f() {}\n",
                "// / d\nfn f() {}\n",
                Some(false),
            ),
            (
                "block_comment with a doc marker",
                ATOMIC,
                "/** d */\nfn f() {}\n",
                "/* * d */\nfn f() {}\n",
                Some(false),
            ),
            (
                "integer_literal with a suffix",
                ATOMIC,
                "fn f() -> u8 {\n    1u8\n}\n",
                "fn f() -> u8 {\n    1 u8\n}\n",
                None,
            ),
            (
                "float_literal with a suffix",
                ATOMIC,
                "fn f() -> f32 {\n    1.0f32\n}\n",
                "fn f() -> f32 {\n    1.0 f32\n}\n",
                None,
            ),
            (
                "identifier, raw (`r#`)",
                ATOMIC,
                "fn r#type() {}\n",
                "fn r# type() {}\n",
                None,
            ),
            (
                "shebang",
                ATOMIC,
                "#!/usr/bin/env x\nfn f() {}\n",
                "#! /usr/bin/env x\nfn f() {}\n",
                Some(false),
            ),
            (
                "macro_rules! (one anonymous token)",
                ATOMIC,
                "macro_rules! m {\n    () => {};\n}\n",
                "macro_rules ! m {\n    () => {};\n}\n",
                None,
            ),
            // ---- tolerant: rustc accepts the spaced text ----
            (
                "attribute_item",
                TOLERANT,
                "#[inline]\nfn f() {}\n",
                "# [inline]\nfn f() {}\n",
                Some(false),
            ),
            (
                "inner_attribute_item",
                TOLERANT,
                "#![allow(dead_code)]\nfn f() {}\n",
                "# ! [allow(dead_code)]\nfn f() {}\n",
                Some(false),
            ),
            (
                "negative_literal",
                TOLERANT,
                "fn f(x: i32) -> i32 {\n    match x { -1 => 0, _ => 1 }\n}\n",
                "fn f(x: i32) -> i32 {\n    match x { - 1 => 0, _ => 1 }\n}\n",
                Some(false),
            ),
            (
                "visibility_modifier",
                TOLERANT,
                "pub(crate) fn f() {}\n",
                "pub (crate) fn f() {}\n",
                Some(false),
            ),
            (
                "tuple index (field_expression)",
                TOLERANT,
                "fn f(t: ((u8, u8), u8)) -> u8 {\n    t.0.1\n}\n",
                "fn f(t: ((u8, u8), u8)) -> u8 {\n    t . 0 . 1\n}\n",
                Some(false),
            ),
            (
                "closing `>>` of generics",
                TOLERANT,
                "fn f(x: Vec<Vec<u8>>) {}\n",
                "fn f(x: Vec<Vec<u8> >) {}\n",
                Some(false),
            ),
            (
                "`&&` as two references",
                TOLERANT,
                "fn f() {\n    let _y = &&1;\n}\n",
                "fn f() {\n    let _y = & &1;\n}\n",
                Some(false),
            ),
            (
                "`||` as an empty closure",
                TOLERANT,
                "fn f() {\n    let _c = || 1;\n}\n",
                "fn f() {\n    let _c = | | 1;\n}\n",
                Some(false),
            ),
            (
                "use_wildcard",
                TOLERANT,
                "use a::*;\n",
                "use a:: *;\n",
                Some(false),
            ),
            (
                "turbofish",
                TOLERANT,
                "fn f() {\n    let _v = Vec::<u8>::new();\n}\n",
                "fn f() {\n    let _v = Vec:: <u8> :: new();\n}\n",
                Some(false),
            ),
            (
                "range_pattern",
                TOLERANT,
                "fn f(x: u8) -> u8 {\n    match x { 0..=5 => 1, _ => 2 }\n}\n",
                "fn f(x: u8) -> u8 {\n    match x { 0 ..= 5 => 1, _ => 2 }\n}\n",
                Some(false),
            ),
        ];
        let mut bad = Vec::new();
        for (kind, verdict, plain, spaced, want) in rows {
            let got = try_per_hunk(plain, spaced);
            let want = want.map(|w| vec![w]);
            if got != want {
                bad.push(format!("{kind} ({verdict}): got {got:?}, want {want:?}"));
            }
            if *verdict == ATOMIC && got.as_deref() == Some(&[true]) {
                bad.push(format!(
                    "{kind}: an atomic node was labeled whitespace_only"
                ));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// G1 to G4 of the M1.4 re-review. rustc lexes each maximal run of
    /// non-whitespace bytes on its own, and tree-sitter splits tokens more finely
    /// than that. Removing a space between two tokens of the grammar can merge
    /// them into one rustc token (a literal suffix `1as`, the `<-` of `x <-1`, a
    /// reserved prefix `return"x"`), and a shebang is a shebang only at byte 0.
    /// Each pair below is a text that compiles and the same text with a space
    /// removed (or added) that rustc 1.100.1 rejects or reads differently, and
    /// tree-sitter parses both clean. None may be `whitespace_only`. The macro
    /// cases that were already covered stay here as controls.
    #[test]
    fn removing_a_space_between_tokens_that_rustc_glues_is_not_whitespace_only() {
        let wrap = |ret: &str, body: &str| format!("fn f() -> {ret} {{\n    {body}\n}}\n");
        let pair = |ret: &str, a: &str, b: &str| (wrap(ret, a), wrap(ret, b));
        let mut cases: Vec<(&str, String, String)> = Vec::new();
        let mut add = |name: &'static str, (o, n): (String, String)| cases.push((name, o, n));
        // G1: literal suffixes.
        add("1 as u8", pair("u8", "1 as u8", "1as u8"));
        add("1.0 as f32", pair("f32", "1.0 as f32", "1.0as f32"));
        add("'a' as u8", pair("u8", "'a' as u8", "'a'as u8"));
        add(
            "\"a\" as &str",
            pair("&'static str", "\"a\" as &str", "\"a\"as &str"),
        );
        add(
            "b\"x\" as &[u8; 1]",
            pair(
                "&'static [u8; 1]",
                "b\"x\" as &[u8; 1]",
                "b\"x\"as &[u8; 1]",
            ),
        );
        // `0x1as u8` is hex digits `1a` and a suffix `s` for the grammar, which
        // refuses it (no label); binary and octal show the same glue.
        add("0b1 as u8", pair("u8", "0b1 as u8", "0b1as u8"));
        add("0o1 as u8", pair("u8", "0o1 as u8", "0o1as u8"));
        add(
            "1 if true",
            (
                "fn f(x: u8) -> u8 {\n    match x { 1 if true => 0, _ => 1 }\n}\n".to_string(),
                "fn f(x: u8) -> u8 {\n    match x { 1if true => 0, _ => 1 }\n}\n".to_string(),
            ),
        );
        // G2: `<-` is one token for rustc.
        add(
            "x < -1",
            (
                "fn f(x: i32) -> bool {\n    x < -1\n}\n".to_string(),
                "fn f(x: i32) -> bool {\n    x <-1\n}\n".to_string(),
            ),
        );
        // G3: a shebang off byte 0 (the dedicated test below checks the facts).
        let sb = "#!/usr/bin/env x\nfn f() {}\n";
        add(
            "a newline before a shebang",
            (sb.to_string(), format!("\n{sb}")),
        );
        add(
            "a space before a shebang",
            (sb.to_string(), format!(" {sb}")),
        );
        // G4: reserved prefixes (edition 2021 and later).
        add(
            "break 'o",
            (
                "fn f() {\n    'o: loop { break 'o; }\n}\n".to_string(),
                "fn f() {\n    'o: loop { break'o; }\n}\n".to_string(),
            ),
        );
        add(
            "extern \"C\"",
            (
                "extern \"C\" fn f() {}\n".to_string(),
                "extern\"C\" fn f() {}\n".to_string(),
            ),
        );
        add(
            "return \"x\"",
            pair("&'static str", "return \"x\";", "return\"x\";"),
        );
        add("return 'a'", pair("char", "return 'a';", "return'a';"));
        add(
            "in \"abc\"",
            (
                "fn f() {\n    for _c in \"abc\".chars() {}\n}\n".to_string(),
                "fn f() {\n    for _c in\"abc\".chars() {}\n}\n".to_string(),
            ),
        );
        // The macro cases that were covered before, and a space added instead of
        // removed.
        add(
            "a+b to a + b in a macro",
            (
                "fn f() {\n    m!(a+b);\n}\n".to_string(),
                "fn f() {\n    m!(a + b);\n}\n".to_string(),
            ),
        );
        add(
            "a + b to a+b in a macro",
            (
                "fn f() {\n    m!(a + b);\n}\n".to_string(),
                "fn f() {\n    m!(a+b);\n}\n".to_string(),
            ),
        );
        add("a space added: 1 as u8", pair("u8", "1as u8", "1 as u8"));
        let mut bad = Vec::new();
        for (name, old, new) in &cases {
            let got = try_per_hunk(old, new);
            if got
                .as_ref()
                .is_none_or(|v| v.is_empty() || v.contains(&true))
            {
                bad.push(format!("{name}: {got:?}\n--- old\n{old}--- new\n{new}"));
            }
        }
        assert!(cases.len() >= 19, "{}", cases.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// G3: rustc strips a shebang only at byte 0, and tree-sitter takes one after
    /// whitespace. A side with a shebang off byte 0 has no tokens, so no pair
    /// that includes it gets a whitespace proof (R63). A shebang at byte 0 is one
    /// ordinary token, and a re-indented body is still `whitespace_only`.
    /// H1 of the third M1.4 review. tree-sitter ends a doc comment token
    /// (`///`, `//!`) with its line ending, so the next token starts exactly where
    /// the comment ends. Whitespace is inside the comment token, so rustc sees a
    /// run boundary there: the next token is not "adjacent" in the sense of rule
    /// B. Re-indenting doc-commented items must stay `whitespace_only`, as it is
    /// with a plain `//` comment.
    #[test]
    fn a_token_after_a_doc_comment_is_not_adjacent_to_it() {
        for doc in ["/// d", "//! d"] {
            let old = format!("mod m {{\n{doc}\nfn f() {{}}\n}}\n");
            let new = format!("mod m {{\n    {doc}\n    fn f() {{}}\n}}\n");
            assert_eq!(per_hunk(&old, &new), [true], "doc comment {doc:?}");
        }
        let old = "impl S {\n/// a\nfn f() {}\n/// b\nfn g() {}\n}\n";
        let new = "impl S {\n    /// a\n    fn f() {}\n    /// b\n    fn g() {}\n}\n";
        assert!(
            per_hunk(old, new).iter().all(|&b| b),
            "two doc-commented fns"
        );
        // The controls that were already true.
        for c in ["// d", "/** d */"] {
            let old = format!("mod m {{\n{c}\nfn f() {{}}\n}}\n");
            let new = format!("mod m {{\n    {c}\n    fn f() {{}}\n}}\n");
            assert_eq!(per_hunk(&old, &new), [true], "control {c:?}");
        }
    }

    /// H2 of the third M1.4 review: a blank line inserted after a doc comment
    /// changes the bit of a token outside every hunk (`fn`), which no hunk checks.
    /// The bit must not depend on it: the token after a token that ends in
    /// whitespace is never adjacent.
    #[test]
    fn the_adjacency_bit_after_a_token_that_ends_in_whitespace_is_clear() {
        let facts_of = |src: &str| {
            let mut p = Parsers::new();
            side(&mut p, Language::Rust, src.as_bytes()).expect("parses clean")
        };
        let one = facts_of("/// d\nfn f() {}\n");
        let two = facts_of("/// d\n\nfn f() {}\n");
        let fn_bits = |f: &Side| {
            f.facts
                .tokens
                .as_ref()
                .expect("rust tokens")
                .iter()
                .find(|t| &f.src[t.start as usize..t.end as usize] == b"fn")
                .map(|t| t.bits)
                .expect("a `fn` token")
        };
        assert_eq!(fn_bits(&one), fn_bits(&two));
        assert_eq!(
            per_hunk("/// d\nfn f() {}\n", "/// d\n\nfn f() {}\n"),
            [true]
        );
    }

    #[test]
    fn shebang_off_byte_zero_has_no_token_proof() {
        let sb = "#!/usr/bin/env x\nfn f() {}\n";
        let mut p = Parsers::new();
        for off in ["\n", " "] {
            let moved = format!("{off}{sb}");
            let new = side(&mut p, Language::Rust, moved.as_bytes()).expect("clean");
            assert!(new.facts.tokens.is_none(), "{moved:?}");
            assert_eq!(per_hunk(sb, &moved), [false], "{moved:?}");
            // Either direction.
            assert_eq!(per_hunk(&moved, sb), [false], "{moved:?}");
            // And a pair of two such sides: no proof, whatever the bytes.
            let both = format!("{off}{off}{sb}");
            assert_eq!(per_hunk(&moved, &both), [false], "{both:?}");
        }
        // The positive control: at byte 0, unchanged, with a re-indented body.
        let old = "#!/usr/bin/env x\nfn f() {\nlet x = 1;\n}\n";
        let new = "#!/usr/bin/env x\nfn f() {\n    let x = 1;\n}\n";
        let side0 = side(&mut p, Language::Rust, old.as_bytes()).expect("clean");
        assert!(side0.facts.tokens.is_some());
        assert_eq!(per_hunk(old, new), [true]);
    }

    /// A rich sample for the systematic test below: generics, lifetimes and
    /// labels, closures, `&&`, ranges, turbofish, attributes, macros, strings,
    /// raw strings, characters, byte literals, numbers with suffixes, casts, a
    /// `match` with guards, `unsafe`, `async` and `where` clauses.
    const RICH: &str = r###"//! A sample for the systematic adjacency test.
#![allow(dead_code)]
use std::collections::BTreeMap;
use std::fmt::{self, Debug};

macro_rules! twice {
    ($e:expr) => { $e + $e };
    ($($x:tt),*) => { 0 };
}

#[derive(Debug, Clone)]
pub struct Holder<'a, T: Debug + 'a> {
    pub name: &'a str,
    pub items: Vec<T>,
}

impl<'a, T> Holder<'a, T>
where
    T: Debug + Clone + 'a,
{
    pub fn new(name: &'a str) -> Self {
        Holder { name, items: Vec::new() }
    }

    #[inline]
    pub fn first(&self) -> Option<&T> {
        self.items.first()
    }
}

extern "C" fn callback(x: u8) -> u8 {
    x as u8 + 1
}

pub fn numbers(x: i32, y: u8) -> (i64, u8, f32, u32) {
    let a = 1 as u8;
    let b = 2.5 as f32;
    let c = 0xff as u32;
    let d = 1_000u32 + 2u32;
    let e = 3.5f32 * 2.0f32;
    let neg = x < -1;
    let pair = (x as i64, y as u8);
    let ok = a < 3 && b > 1.0 || neg;
    if ok { return (pair.0, pair.1, e, c + d); }
    (pair.0, a, b, c)
}

pub fn text(n: u8) -> String {
    let raw = r#"a "quoted" word"#;
    let bytes = b"xy";
    let ch = 'x';
    let by = b'z';
    let s = "a b";
    for c in "abc".chars() { let _ = c; }
    if n > 2 { return "x".to_string(); }
    format!("{} {} {:?} {} {}", raw, s, bytes, ch, by)
}

pub fn control(items: &[u8]) -> u8 {
    let mut total = 0u8;
    'outer: for i in 0..=3 {
        for j in 0..i {
            if j > 2 { break 'outer; }
            match items.get(j) {
                Some(1) if i > 0 => total += 1,
                Some(v) if *v > 4 => total += *v,
                Some(_) | None => {}
            }
        }
    }
    let f = |x: u8| x + 1;
    let g = || 7u8;
    let v = Vec::<u8>::new();
    let m: BTreeMap<u8, u8> = BTreeMap::new();
    let r = &&total;
    println!("{} {} {}", f(total), g(), v.len() + m.len() + **r as usize);
    total
}

pub async fn later(x: u8) -> u8 {
    let y = other(x).await;
    y + 1
}

async fn other(x: u8) -> u8 {
    x
}

pub fn raw(p: *const u8) -> u8 {
    unsafe { *p }
}

pub fn run(items: &[u8]) -> u8 {
    let x = twice!(1);
    let y = control(items) + callback(1);
    x + y
}
"###;

    /// Every change of the space between two tokens of the sample is a change of
    /// the token sequence for the adjacency rule (G1 to G4): where two tokens
    /// touch, insert one space between them, and where exactly one space or tab
    /// lies between two tokens, remove it. No hunk that touches the edit may be
    /// `whitespace_only`. The count of mutants is asserted so that the test cannot
    /// pass without exercising anything. A mutant that does not parse clean on
    /// either side gets no label and is skipped.
    #[test]
    fn changing_adjacency_anywhere_is_never_whitespace_only() {
        let base = RICH.as_bytes();
        assert!(RICH.lines().count() >= 60, "{}", RICH.lines().count());
        let mut p = Parsers::new();
        let b = side(&mut p, Language::Rust, base).expect("the sample parses clean");
        let toks: Vec<Tok> = b.facts.tokens.clone().expect("tokens");
        let (mut added, mut removed, mut skipped) = (0usize, 0usize, 0usize);
        let mut bad = Vec::new();
        for w in toks.windows(2) {
            let (first, next) = (w[0], w[1]);
            let (pos, gap) = (first.end as usize, (next.start - first.end) as usize);
            // A token that ends in whitespace (a doc comment keeps its line ending)
            // is not adjacent to the next one in the sense of rule B (H1 of the third
            // review), so a space added after it is a plain re-indent.
            let ends_in_space = pos
                .checked_sub(1)
                .and_then(|i| base.get(i))
                .is_some_and(|&c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'));
            let edit = match (gap, base.get(pos)) {
                (0, _) if ends_in_space => continue,
                (0, _) => Edit {
                    pos,
                    del: 0,
                    ins: " ",
                },
                (1, Some(b' ' | b'\t')) => Edit {
                    pos,
                    del: 1,
                    ins: "",
                },
                _ => continue,
            };
            let (del, ins) = (edit.del, edit.ins.len());
            let mutant = apply(base, &[edit]);
            let Some(m) = side(&mut p, Language::Rust, &mutant) else {
                skipped += 1;
                continue;
            };
            if ins > 0 {
                added += 1;
            } else {
                removed += 1;
            }
            let hunks = diff_lines(base, &mutant);
            let mut touched = 0;
            for h in &hunks {
                let old_r = byte_range(&b.starts, base.len(), h.old_start, h.old_len);
                let new_r = byte_range(&m.starts, mutant.len(), h.new_start, h.new_len);
                if touches(&old_r, pos, pos + del) || touches(&new_r, pos, pos + ins) {
                    touched += 1;
                    if judge(&b, &m, h) {
                        bad.push(format!(
                            "{h:?} at {pos}: {:?}",
                            String::from_utf8_lossy(
                                &mutant[pos.saturating_sub(12)..(pos + 12).min(mutant.len())]
                            )
                        ));
                    }
                }
            }
            assert!(touched > 0, "no hunk touches the edit at {pos}");
        }
        eprintln!("adjacency mutants: {added} added, {removed} removed, {skipped} skipped");
        assert!(added + removed >= 200, "{added} + {removed}");
        assert!(added >= 50 && removed >= 50, "{added}, {removed}");
        assert!(bad.is_empty(), "{} labeled:\n{}", bad.len(), bad.join("\n"));
    }

    /// Pins a decision of the owner's delegate (ADR 0023, "What the label does not
    /// mean"; R63): `whitespace_only` means the tokens are the same, not that the
    /// program does the same. Each change below moves a line or column value that
    /// the program can read (`column!()`, `line!()`) and is still labeled. If a
    /// later change makes any of them `false`, that is a change of the label's
    /// meaning and needs a new ruling, not a quiet edit of this test.
    #[test]
    fn layout_changes_that_move_line_and_column_values_are_still_whitespace_only() {
        let cases: &[(&str, &str, &str)] = &[
            (
                "re-indent a line that reads column!()",
                "fn f() -> u32 {\n    let c = column!();\n    c\n}\n",
                "fn f() -> u32 {\n        let c = column!();\n    c\n}\n",
            ),
            (
                "break (1, line!()) over two lines",
                "fn f() -> (u32, u32) {\n    (1, line!())\n}\n",
                "fn f() -> (u32, u32) {\n    (1,\n     line!())\n}\n",
            ),
            (
                "insert a blank line before a line!() that comes later",
                "fn f() -> u32 {\n    line!()\n}\n",
                "fn f() -> u32 {\n\n    line!()\n}\n",
            ),
        ];
        for (name, old, new) in cases {
            assert_eq!(per_hunk(old, new), [true], "{name}");
        }
    }

    /// A pair whose old range holds only a blank line is equal to an empty new
    /// range, and a pair of two empty ranges is not asked here.
    #[test]
    fn an_empty_range_on_one_side_with_only_blank_lines_on_the_other_is_whitespace_only() {
        let mut p = Parsers::new();
        let old = side(&mut p, Language::Rust, b"fn a() {}\n\n\nfn b() {}\n").expect("clean");
        let new = side(&mut p, Language::Rust, b"fn a() {}\nfn b() {}\n").expect("clean");
        let h = LineHunk {
            old_start: 1,
            old_len: 2,
            new_start: 1,
            new_len: 0,
        };
        assert!(judge(&old, &new, &h));
        let swapped = LineHunk {
            old_start: 1,
            old_len: 0,
            new_start: 1,
            new_len: 2,
        };
        assert!(judge(&new, &old, &swapped));
    }

    /// A token that straddles the edge of a hunk counts whole. The hunk below is
    /// built by hand: the line it names is the same text on both sides, and the
    /// string that contains it differs elsewhere. The part of the string inside
    /// the range is equal, the whole token is not.
    #[test]
    fn a_straddling_token_counts_whole() {
        let mut p = Parsers::new();
        let old = side(
            &mut p,
            Language::Rust,
            b"fn f() {\n    let s = \"a\nb\nc\";\n}\n",
        )
        .expect("clean");
        let new = side(
            &mut p,
            Language::Rust,
            b"fn f() {\n    let s = \"x\nb\nc\";\n}\n",
        )
        .expect("clean");
        let h = LineHunk {
            old_start: 2,
            old_len: 1,
            new_start: 2,
            new_len: 1,
        };
        assert!(!judge(&old, &new, &h));
    }

    /// A run of bytes that the grammar does not place in a token is a `GAP`
    /// token, and its bytes are compared like any other token's.
    #[test]
    fn a_changed_gap_run_is_not_whitespace_only() {
        let a = "macro_rules! m { ($($b:tt)=>*) => { } }\n";
        let b = "macro_rules! m { ($($b:tt)::*) => { } }\n";
        let mut p = Parsers::new();
        let (old, new) = (
            side(&mut p, Language::Rust, a.as_bytes()).expect("clean"),
            side(&mut p, Language::Rust, b.as_bytes()).expect("clean"),
        );
        let gaps = |s: &Side| -> usize {
            s.facts
                .tokens
                .as_ref()
                .expect("tokens")
                .iter()
                .filter(|t| t.kind == GAP)
                .count()
        };
        assert_eq!((gaps(&old), gaps(&new)), (1, 1), "the case needs a gap");
        assert_eq!(per_hunk(a, b), [false]);
        // And the same gap with other whitespace around it is equal.
        let c = "macro_rules! m {\n    ($($b:tt)=>*) => { }\n}\n";
        assert_eq!(per_hunk(a, c), [true]);
    }

    /// Without tokens (a Python file, or a side with no facts) the answer is
    /// `false`, whatever the bytes.
    #[test]
    fn no_tokens_gives_false() {
        let mut p = Parsers::new();
        let py = |s: &mut Parsers, src: &str| side(s, Language::Python, src.as_bytes()).expect("");
        let (old, new) = (py(&mut p, "x = 1\n"), py(&mut p, "x = 1\n\n"));
        assert!(old.facts.tokens.is_none());
        let h = LineHunk {
            old_start: 1,
            old_len: 0,
            new_start: 1,
            new_len: 1,
        };
        assert!(!judge(&old, &new, &h));
        // One side with tokens and one without.
        let rs = side(&mut p, Language::Rust, b"fn f() {}\n").expect("clean");
        let rs2 = side(&mut p, Language::Rust, b"fn f() {}\n\n").expect("clean");
        assert!(judge(&rs, &rs2, &h));
        assert!(!judge(&rs, &new, &h));
        assert!(!judge(&old, &rs2, &h));
    }

    #[test]
    fn line_starts_match_the_line_diff() {
        let inputs: &[&[u8]] = &[
            b"",
            b"a",
            b"a\n",
            b"a\nb",
            b"a\nb\n",
            b"\n",
            b"\n\n",
            b"a\r\nb\r\n",
            b"a\r\nb",
            b"\r",
            b"\r\n",
            b"x\n\ny",
            b"\r\r\n\n",
        ];
        for src in inputs {
            let starts = line_starts(src);
            let n = usize::try_from(line_count(src)).expect("small");
            assert_eq!(starts.len(), n, "{src:?}");
            // The starts are the running sum of the lengths of `lines`.
            let mut at = 0u32;
            let mut want = Vec::new();
            for line in lines(src) {
                want.push(at);
                at += u32::try_from(line.len()).expect("small");
            }
            assert_eq!(starts, want, "{src:?}");
            // The diff against an empty file is one hunk of that many lines.
            let hunks = diff_lines(src, b"");
            let total: usize = hunks.iter().map(|h| h.old_len).sum();
            assert_eq!(total, n, "{src:?}");
            let hunks = diff_lines(b"", src);
            let total: usize = hunks.iter().map(|h| h.new_len).sum();
            assert_eq!(total, n, "{src:?}");
        }
    }

    #[test]
    fn byte_range_clamps_and_never_panics() {
        let src = b"ab\ncd\n";
        let starts = line_starts(src);
        assert_eq!(starts, [0, 3]);
        let r = |first, count| byte_range(&starts, src.len(), first, count);
        assert_eq!(r(0, 1), 0..3);
        assert_eq!(r(1, 1), 3..6);
        assert_eq!(r(0, 2), 0..6);
        // An empty range is at the start of its line.
        assert_eq!(r(0, 0), 0..0);
        assert_eq!(r(1, 0), 3..3);
        // Past the lines: clamped to the end.
        assert_eq!(r(2, 0), 6..6);
        assert_eq!(r(2, 1), 6..6);
        assert_eq!(r(5, 3), 6..6);
        assert_eq!(r(1, 9), 3..6);
        assert_eq!(r(usize::MAX, usize::MAX), 6..6);
        assert_eq!(r(1, usize::MAX), 3..6);
        assert_eq!(r(0, usize::MAX), 0..6);
        // No starts at all, or starts past the end: clamped.
        assert_eq!(byte_range(&[], 5, 0, 1), 5..5);
        assert_eq!(byte_range(&[], 0, 0, 0), 0..0);
        assert_eq!(byte_range(&[0, 99], 6, 1, 1), 6..6);
        assert_eq!(byte_range(&[0, 99], 6, 0, 2), 0..6);
        // No length, no bytes.
        assert_eq!(byte_range(&starts, 0, 0, 2), 0..0);
        // Starts that go backwards (a hostile list) give an empty range, not a
        // reversed one.
        assert_eq!(byte_range(&[4, 2], 6, 0, 1), 4..4);
    }

    // ---- the property test -------------------------------------------------

    /// A counter-based generator (splitmix64): the same index gives the same
    /// numbers. No clock and no system randomness.
    struct Rng(u64);

    impl Rng {
        fn new(i: u64) -> Self {
            Rng(i.wrapping_mul(0xD1B5_4A32_D192_ED03) ^ 0x5EED_0000_0000_0001)
        }

        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % u64::try_from(n).expect("small")).expect("small")
        }
    }

    /// A real-looking file of more than 40 lines with a macro, a string, a
    /// comment, a raw string, an attribute and a block comment.
    const BASE: &str = "\
//! A small module for tests.
use std::collections::BTreeMap;
use std::fmt;

/// A named counter.
#[derive(Debug, Clone, PartialEq)]
pub struct Counter {
    pub name: String,
    count: u32,
    limit: u32,
}

/* The table of messages,
   one for each state. */
const TEMPLATE: &str = r#\"count: {}
limit: {}\"#;

impl Counter {
    pub fn new(name: &str, limit: u32) -> Self {
        Counter { name: name.to_string(), count: 0, limit }
    }

    // Add one, and stop at the limit.
    pub fn bump(&mut self) -> bool {
        if self.count >= self.limit {
            return false;
        }
        self.count += 1;
        true
    }

    pub fn report(&self) -> String {
        let label = \"counter\";
        format!(\"{}: {} of {}\", label, self.count, self.limit)
    }
}

impl fmt::Display for Counter {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, \"{}={}\", self.name, self.count)
    }
}

pub fn tally(items: &[&str]) -> BTreeMap<String, u32> {
    let mut seen = BTreeMap::new();
    for item in items {
        // Count each name once more.
        *seen.entry(item.to_string()).or_insert(0) += 1;
    }
    println!(\"{} names, {}\", seen.len(), items.len() + 2);
    seen
}
";

    /// The kind, bits and exact bytes of each token, for an independent
    /// comparison of two whole files.
    fn view(s: &Side) -> Vec<(u16, u8, &[u8])> {
        s.facts
            .tokens
            .as_ref()
            .expect("tokens")
            .iter()
            .map(|t| {
                (
                    t.kind,
                    t.bits,
                    s.src.get(t.start as usize..t.end as usize).expect("range"),
                )
            })
            .collect()
    }

    /// A change of a byte range of the base: replace `del` bytes at `pos` with
    /// `ins`.
    struct Edit {
        pos: usize,
        del: usize,
        ins: &'static str,
    }

    fn apply(base: &[u8], edits: &[Edit]) -> Vec<u8> {
        let mut order: Vec<&Edit> = edits.iter().collect();
        order.sort_by_key(|e| std::cmp::Reverse(e.pos));
        let mut out = base.to_vec();
        for e in order {
            out.splice(e.pos..e.pos + e.del, e.ins.bytes());
        }
        out
    }

    fn is_ident(b: &[u8]) -> bool {
        b.first()
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
            && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
    }

    /// A random semantic edit of the base, found by looking at its tokens.
    fn semantic_edit(rng: &mut Rng, src: &[u8], toks: &[Tok]) -> Option<Edit> {
        let family = rng.below(6);
        for _ in 0..200 {
            let t = *toks.get(rng.below(toks.len()))?;
            let (s, e) = (t.start as usize, t.end as usize);
            let bytes = src.get(s..e)?;
            let edit = match family {
                // Rename an identifier.
                0 if is_ident(bytes) => Edit {
                    pos: e,
                    del: 0,
                    ins: "x",
                },
                // Change a number.
                1 if bytes.iter().all(u8::is_ascii_digit) => Edit {
                    pos: e,
                    del: 0,
                    ins: "7",
                },
                // Edit the text of a line comment.
                2 if bytes.starts_with(b"//") => Edit {
                    pos: s + 2,
                    del: 0,
                    ins: "q",
                },
                // Edit the text of a block comment.
                3 if bytes.starts_with(b"/*") => Edit {
                    pos: s + 2,
                    del: 0,
                    ins: "q",
                },
                // Insert a character in a string or a raw string.
                4 if bytes.starts_with(b"\"") || bytes.starts_with(b"r#\"") => {
                    let quote = bytes.iter().position(|&c| c == b'"')?;
                    Edit {
                        pos: s + quote + 1,
                        del: 0,
                        ins: "q",
                    }
                }
                // Delete a token.
                5 if t.kind != GAP => Edit {
                    pos: s,
                    del: e - s,
                    ins: "",
                },
                _ => continue,
            };
            return Some(edit);
        }
        None
    }

    /// A random change of the whitespace between two tokens of the base.
    fn reflow_edit(rng: &mut Rng, toks: &[Tok]) -> Option<Edit> {
        const INS: [&str; 9] = [" ", "\t", "\n", "\n\n", "\n    ", "", "  ", " \n", "\n\t"];
        let j = rng.below(toks.len().checked_sub(1)?);
        let (a, b) = (toks.get(j)?, toks.get(j + 1)?);
        let (pos, del) = (a.end as usize, (b.start - a.end) as usize);
        let ins = INS[rng.below(INS.len())];
        if del == 0 && ins.is_empty() {
            return None;
        }
        Some(Edit { pos, del, ins })
    }

    fn line_of(starts: &[u32], pos: usize) -> usize {
        starts
            .partition_point(|&s| s as usize <= pos)
            .saturating_sub(1)
    }

    /// Closed intersection of two byte ranges.
    fn touches(a: &Range<usize>, lo: usize, hi: usize) -> bool {
        a.start <= hi && lo <= a.end
    }

    #[test]
    fn reflow_never_labels_a_semantic_edit() {
        let base = BASE.as_bytes();
        assert!(BASE.lines().count() >= 40);
        let mut p = Parsers::new();
        let b = side(&mut p, Language::Rust, base).expect("the base parses clean");
        let toks: Vec<Tok> = b.facts.tokens.clone().expect("tokens");
        let (mut semantic, mut reflow, mut skipped) = (0usize, 0usize, 0usize);
        let (mut hunks_total, mut hunks_true) = (0usize, 0usize);
        // 400 draws: since G1 to G4 the generator's added spaces between adjacent
        // tokens are not whole-file token-equal, so the filter below drops them
        // and fewer than 30 reflow mutants survive 200 draws. The thresholds are
        // the same.
        for i in 0..400u64 {
            let mut rng = Rng::new(i);
            let is_semantic = i % 2 == 0;
            let mut edits = Vec::new();
            let mut site = None;
            if is_semantic {
                let Some(e) = semantic_edit(&mut rng, base, &toks) else {
                    skipped += 1;
                    continue;
                };
                site = Some((e.pos, e.del, e.ins.len()));
                edits.push(e);
            }
            // Reflow edits, at least 3 lines from the semantic edit.
            let want = if is_semantic {
                rng.below(4)
            } else {
                1 + rng.below(4)
            };
            let mut used = std::collections::BTreeSet::new();
            for _ in 0..want {
                let Some(e) = reflow_edit(&mut rng, &toks) else {
                    continue;
                };
                if !used.insert(e.pos) {
                    continue;
                }
                if let Some((p0, d0, _)) = site {
                    let near = line_of(&b.starts, e.pos).abs_diff(line_of(&b.starts, p0)) < 3
                        || line_of(&b.starts, e.pos).abs_diff(line_of(&b.starts, p0 + d0)) < 3;
                    if near {
                        continue;
                    }
                }
                edits.push(e);
            }
            let mutant = apply(base, &edits);
            let Some(m) = side(&mut p, Language::Rust, &mutant) else {
                skipped += 1;
                continue;
            };
            let hunks = diff_lines(base, &mutant);
            let answers: Vec<bool> = hunks.iter().map(|h| judge(&b, &m, h)).collect();
            if let Some((pos, del, ins)) = site {
                semantic += 1;
                // The site in the new text: earlier edits shift it.
                let shift: isize = edits
                    .iter()
                    .filter(|e| e.pos < pos)
                    .map(|e| e.ins.len() as isize - e.del as isize)
                    .sum();
                let new_pos = pos.saturating_add_signed(shift);
                let mut touched = 0;
                for (h, ok) in hunks.iter().zip(&answers) {
                    let old_r = byte_range(&b.starts, base.len(), h.old_start, h.old_len);
                    let new_r = byte_range(&m.starts, mutant.len(), h.new_start, h.new_len);
                    if touches(&old_r, pos, pos + del) || touches(&new_r, new_pos, new_pos + ins) {
                        touched += 1;
                        assert!(
                            !ok,
                            "mutant {i}: a hunk that touches a semantic edit is whitespace-only: \
                             {h:?}\n{}",
                            String::from_utf8_lossy(&mutant)
                        );
                    }
                }
                assert!(touched > 0, "mutant {i}: no hunk touches the edit");
            } else {
                if view(&b) != view(&m) {
                    // Not a reflow edit after all (a token joined, a space in a
                    // macro, a comment that swallowed a line).
                    skipped += 1;
                    continue;
                }
                reflow += 1;
                hunks_total += answers.len();
                hunks_true += answers.iter().filter(|&&a| a).count();
            }
        }
        eprintln!(
            "mutants: {semantic} semantic, {reflow} reflow, {skipped} skipped; \
             reflow hunks: {hunks_true} of {hunks_total} whitespace-only"
        );
        assert!(semantic >= 60, "{semantic}");
        assert!(reflow >= 30, "{reflow}");
        assert!(
            hunks_total > 0 && hunks_true * 10 >= hunks_total * 9,
            "{hunks_true} of {hunks_total}"
        );
    }
}
