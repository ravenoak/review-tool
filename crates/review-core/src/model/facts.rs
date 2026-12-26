//! Facts read from the tree of a clean parse, for the change kinds (ADR 0023, R62
//! to R64).
//!
//! `extract` runs inside the closure of `Parsers::parse_with`, so it sees the
//! tree only there and copies out what it needs:
//!
//! * the children of the root node (the items of a file), each with a class
//!   (R64: a definition, a decoration, or other), for `moved`;
//! * for Rust, the token sequence (R63), for `whitespace_only`.
//!
//! The walk is a `TreeCursor` loop and never recurses: a 1 MiB file reaches depth
//! 524,289 (R60). It counts the nodes it visits and stops at `walk_cap(len)`. The
//! worst rate measured is 2.0 nodes per byte, so the cap `3 * len + 4096` is
//! never reached by a real parse. A side over the cap has no facts: no label, and
//! not a parse reason (R62).
//!
//! The kind ids of a token are valid only for the pinned grammar. Never store them.
use tree_sitter::Tree;

use super::language::Language;

/// What a child of the root is, for `moved` (R64).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// An item that a move is about: a function, a type, an `impl` and so on.
    Definition,
    /// A comment or a Rust `attribute_item`: it may travel with an item.
    Decoration,
    /// Anything else: an import, a statement, an inner attribute, `mod m;`.
    Other,
}

/// One named child of the root node: its class and byte range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Child {
    pub class: Class,
    pub start: u32,
    pub end: u32,
}

/// The kind of a `GAP` token: bytes between tokens that are not all ASCII
/// whitespace. No grammar has this many kinds.
pub(crate) const GAP: u16 = u16::MAX;

/// Bit 0 of `Tok::bits`: inside a node whose kind starts with `token_` (a macro
/// or attribute token tree).
pub(crate) const IN_MACRO: u8 = 1;
/// Bit 1 of `Tok::bits`: no byte between this token and the previous token. Set
/// only together with `IN_MACRO`: outside a token tree the space between two
/// tokens does not matter to a macro, and inside one it does (`stringify!(a+b)`
/// and `stringify!(a + b)` differ).
pub(crate) const ADJACENT: u8 = 2;

/// One token of a Rust file (R63).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tok {
    pub kind: u16,
    pub bits: u8,
    pub start: u32,
    pub end: u32,
}

/// What `extract` found on one side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SideFacts {
    /// The named children of the root, in order.
    pub children: Vec<Child>,
    /// The tokens, sorted and disjoint. `Some` for Rust only.
    pub tokens: Option<Vec<Tok>>,
}

/// The most nodes a walk of a side of `len` bytes may visit (R62).
pub(crate) fn walk_cap(len: usize) -> u64 {
    // RED stub (Task 17).
    let _ = len;
    0
}

/// The facts of a clean tree, or `None` when the walk passes `cap` nodes.
pub(crate) fn extract(lang: Language, tree: &Tree, src: &[u8], cap: u64) -> Option<SideFacts> {
    extract_counted(lang, tree, src, cap).0
}

/// `extract`, and the number of nodes visited, so a test can hold it to the cap.
/// The count never passes `cap`.
pub(crate) fn extract_counted(
    lang: Language,
    tree: &Tree,
    src: &[u8],
    cap: u64,
) -> (Option<SideFacts>, u64) {
    // RED stub (Task 17): no facts yet, and nothing is counted.
    let _ = (lang, tree, src, cap);
    (None, 0)
}

/// ASCII whitespace as R63 means it.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{Limits, Parsers, Verdict};

    /// The facts of `src`, which must parse clean.
    fn facts(lang: Language, src: &[u8]) -> SideFacts {
        let (v, _, r) = Parsers::new().parse_with(lang, src, Limits::DEFAULT, |t| {
            extract(lang, t, src, walk_cap(src.len()))
        });
        assert_eq!(v, Verdict::Clean, "{}", String::from_utf8_lossy(src));
        r.flatten().expect("facts")
    }

    fn rust(src: &str) -> SideFacts {
        facts(Language::Rust, src.as_bytes())
    }

    /// The text of a byte range.
    fn text(src: &str, start: u32, end: u32) -> &str {
        src.get(start as usize..end as usize).expect("in range")
    }

    /// Each child as its text and class.
    fn classes<'a>(src: &'a str, f: &SideFacts) -> Vec<(&'a str, Class)> {
        f.children
            .iter()
            .map(|c| (text(src, c.start, c.end), c.class))
            .collect()
    }

    /// Each token as (kind, bits, text).
    fn toks<'a>(src: &'a str, f: &SideFacts) -> Vec<(u16, u8, &'a str)> {
        f.tokens
            .as_ref()
            .expect("tokens")
            .iter()
            .map(|t| (t.kind, t.bits, text(src, t.start, t.end)))
            .collect()
    }

    #[test]
    fn walk_cap_is_the_documented_formula() {
        assert_eq!(walk_cap(0), 4096);
        assert_eq!(walk_cap(1), 4099);
        assert_eq!(walk_cap(1024 * 1024), 3 * 1024 * 1024 + 4096);
        assert_eq!(walk_cap(usize::MAX), u64::MAX);
    }

    /// R64's lists, pinned: `mod m { }` is a definition and `mod m;` is not, a
    /// comment and `attribute_item` are decorations, and an import, an inner
    /// attribute and a macro call are other. The kind names are the grammar's
    /// (`node-types.json` of tree-sitter-rust 0.24.2).
    #[test]
    fn rust_children_are_classed() {
        use Class::{Decoration as D, Definition as F, Other as O};
        let src = "\
// c
#[x]
#![y]
fn f() {}
struct S;
enum E { A }
union U { a: u8 }
impl S {}
trait T {}
mod m { }
mod n;
type A = u8;
const C: u8 = 1;
static ST: u8 = 1;
macro_rules! mm { () => {} }
use std::fmt;
macro_call!();
/* b */
";
        let want = [
            ("// c", D),
            ("#[x]", D),
            ("#![y]", O),
            ("fn f() {}", F),
            ("struct S;", F),
            ("enum E { A }", F),
            ("union U { a: u8 }", F),
            ("impl S {}", F),
            ("trait T {}", F),
            ("mod m { }", F),
            ("mod n;", O),
            ("type A = u8;", F),
            ("const C: u8 = 1;", F),
            ("static ST: u8 = 1;", F),
            ("macro_rules! mm { () => {} }", F),
            ("use std::fmt;", O),
            ("macro_call!();", O),
            ("/* b */", D),
        ];
        assert_eq!(classes(src, &rust(src)), want);
    }

    #[test]
    fn python_children_are_classed() {
        use Class::{Decoration as D, Definition as F, Other as O};
        let src = "\
# c
import os


def f():
    pass


class C:
    pass


@dec
def g():
    pass


x = 1
";
        let f = facts(Language::Python, src.as_bytes());
        let want = [
            ("# c", D),
            ("import os", O),
            ("def f():\n    pass", F),
            ("class C:\n    pass", F),
            ("@dec\ndef g():\n    pass", F),
            ("x = 1", O),
        ];
        assert_eq!(classes(src, &f), want);
        assert_eq!(f.tokens, None, "tokens are for Rust only");
    }

    /// A leading doc comment and an attribute are siblings of the item, not part
    /// of it (spike M1.3 section 4).
    #[test]
    fn a_doc_comment_and_an_attribute_are_siblings_of_the_item() {
        let src = "/// doc\n#[attr]\nfn f() {}\n";
        let f = rust(src);
        let got: Vec<Class> = f.children.iter().map(|c| c.class).collect();
        assert_eq!(
            got,
            [Class::Decoration, Class::Decoration, Class::Definition]
        );
        assert_eq!(
            text(src, f.children[2].start, f.children[2].end),
            "fn f() {}"
        );
    }

    const SAMPLE: &str = "\
//! Crate docs.
use std::collections::BTreeMap;

/// A thing.
#[derive(Debug, Clone)]
pub struct S<'a> {
    pub name: &'a str,
    count: u32,
}

impl<'a> S<'a> {
    pub fn new(name: &'a str) -> Self {
        let n = name.len() as u32 + 1;
        S { name, count: n * 2 }
    }

    fn describe(&self) -> String {
        let mut m = BTreeMap::new();
        m.insert(self.name, self.count);
        match m.get(\"k\") {
            Some(v) if *v > 1 => format!(\"{}-{:?}\", v, 'c'),
            _ => String::from(\"none\"),
        }
    }
}

fn main() {
    let f = |x: i32| -> i32 { x + 1 };
    println!(\"{}\", f(1) + 2);
    /* done */
}
";

    /// Tokens tile ordinary code: only ASCII whitespace lies between them, and no
    /// `GAP` token is needed. They are sorted, not empty and do not overlap.
    #[test]
    fn tokens_tile_ordinary_rust() {
        let f = rust(SAMPLE);
        let tokens = f.tokens.expect("tokens");
        assert!(tokens.len() > 100);
        let mut end = 0usize;
        for t in &tokens {
            assert_ne!(t.kind, GAP, "{}", text(SAMPLE, t.start, t.end));
            assert!(t.start < t.end);
            assert!(t.start as usize >= end, "sorted and disjoint");
            let between = &SAMPLE.as_bytes()[end..t.start as usize];
            assert!(between.iter().all(|&b| is_space(b)), "{between:?}");
            end = t.end as usize;
        }
        assert!(SAMPLE.as_bytes()[end..].iter().all(|&b| is_space(b)));
        // Outside a token tree nothing carries a bit. The `derive(...)` and
        // `println!(...)` arguments do.
        let flagged = tokens.iter().filter(|t| t.bits != 0).count();
        assert!(flagged > 0 && flagged < 40, "{flagged}");
    }

    /// Bit 1 only ever comes with bit 0.
    #[test]
    fn adjacency_never_comes_without_the_macro_bit() {
        for t in rust(SAMPLE).tokens.expect("tokens") {
            assert!(t.bits & ADJACENT == 0 || t.bits & IN_MACRO != 0, "{t:?}");
        }
    }

    /// A string with spaces, a raw string with a blank line, a line comment and a
    /// block comment with newlines are one token each, and so is a character.
    #[test]
    fn atomic_tokens() {
        let src = "fn f() {\n    let s = \"a  b\";\n    let r = r#\"x\n\ny\"#;\n    // line  c\n    /* blk\n\n c */\n    let c = ' ';\n}\n";
        let f = rust(src);
        let t = toks(src, &f);
        for want in [
            "\"a  b\"",
            "r#\"x\n\ny\"#",
            "// line  c",
            "/* blk\n\n c */",
            "' '",
        ] {
            let n = t.iter().filter(|(_, _, s)| *s == want).count();
            assert_eq!(n, 1, "{want:?} in {t:?}");
            // And no other token lies inside its range.
            let at = src.find(want).expect("present");
            let inside = f
                .tokens
                .as_ref()
                .expect("tokens")
                .iter()
                .filter(|k| (k.start as usize) < at + want.len() && (k.end as usize) > at)
                .count();
            assert_eq!(inside, 1, "{want:?}");
        }
        // A plain string is `string_literal`, a char is `char_literal`, and the
        // kinds differ from each other.
        let kind = |s: &str| t.iter().find(|(_, _, x)| *x == s).expect("token").0;
        assert_ne!(kind("\"a  b\""), kind("' '"));
        assert_ne!(kind("// line  c"), kind("/* blk\n\n c */"));
    }

    /// Inside a macro the space between two tokens is part of the token
    /// sequence, and outside it is not.
    #[test]
    fn macro_tokens_carry_the_adjacency_bits() {
        let tight = "fn f() { m!(a+b); }\n";
        let loose = "fn f() { m!(a + b); }\n";
        let (t, l) = (rust(tight), rust(loose));
        let bits = |src: &str, f: &SideFacts| -> Vec<(u8, String)> {
            toks(src, f)
                .into_iter()
                .skip_while(|(_, _, s)| *s != "m")
                .map(|(_, b, s)| (b, s.to_string()))
                .collect()
        };
        let both = IN_MACRO | ADJACENT;
        let s = |b: u8, x: &str| (b, x.to_string());
        assert_eq!(
            bits(tight, &t),
            [
                s(0, "m"),
                s(0, "!"),
                s(both, "("),
                s(both, "a"),
                s(both, "+"),
                s(both, "b"),
                s(both, ")"),
                s(0, ";"),
                s(0, "}"),
            ]
        );
        assert_eq!(
            bits(loose, &l),
            [
                s(0, "m"),
                s(0, "!"),
                s(both, "("),
                s(both, "a"),
                s(IN_MACRO, "+"),
                s(IN_MACRO, "b"),
                s(both, ")"),
                s(0, ";"),
                s(0, "}"),
            ]
        );
        assert_ne!(toks(tight, &t).len(), 0);
        // The same edit outside a macro gives equal tokens, kinds, bits and text.
        let a = "fn f() { let x = a+b; }\n";
        let b = "fn f() { let x = a + b; }\n";
        let strip = |src: &str, f: &SideFacts| -> Vec<(u16, u8, String)> {
            toks(src, f)
                .into_iter()
                .map(|(k, b, s)| (k, b, s.to_string()))
                .collect()
        };
        assert_eq!(strip(a, &rust(a)), strip(b, &rust(b)));
    }

    /// Bytes between tokens that are not whitespace and that the grammar does not
    /// place in a token become one `GAP` token for each maximal run. The inputs
    /// are ones the grammar parses clean and tiles with a gap: the separator of a
    /// `$(...)` repetition in `macro_rules!` (spike S1a: gaps lie inside token
    /// trees). A gap has the bits of a token in a token tree.
    #[test]
    fn a_gap_run_is_one_gap_token() {
        let both = IN_MACRO | ADJACENT;
        let cases: [(&str, &[(&str, u8)]); 5] = [
            (
                "macro_rules! m { ($a:expr, $($b:tt),*) => { $a } }",
                &[(",", both)],
            ),
            // A run of two bytes is one token.
            ("macro_rules! m { ($($b:tt)=>*) => { } }", &[("=>", both)]),
            ("macro_rules! m { ($($b:tt)::+) => { } }", &[("::", both)]),
            // Whitespace on both sides: no adjacency.
            (
                "macro_rules! m { ($($b:tt) , *) => { } }",
                &[(",", IN_MACRO)],
            ),
            (
                "macro_rules! m { ($($b:tt) -> *) => { } }",
                &[("->", IN_MACRO)],
            ),
        ];
        for (src, want) in cases {
            let f = rust(src);
            let got: Vec<(&str, u8)> = toks(src, &f)
                .into_iter()
                .filter(|(k, _, _)| *k == GAP)
                .map(|(_, b, s)| (s, b))
                .collect();
            assert_eq!(got, want, "{src}");
            // With the gaps, the tokens tile: only whitespace lies between them.
            let mut end = 0usize;
            for k in f.tokens.as_ref().expect("tokens") {
                let between = &src.as_bytes()[end..k.start as usize];
                assert!(between.iter().all(|&b| is_space(b)), "{src}: {between:?}");
                end = k.end as usize;
            }
            assert!(src.as_bytes()[end..].iter().all(|&b| is_space(b)), "{src}");
        }
    }

    /// A walk that would pass the cap gives no facts, and the count never passes
    /// the cap. With the cap at the exact count the walk completes.
    #[test]
    fn a_walk_over_the_cap_has_no_facts() {
        let src = "fn f() { let x = 1 + 2; }\nstruct S;\n";
        for lang in [Language::Rust, Language::Python] {
            let src = if lang == Language::Rust {
                src
            } else {
                "def f():\n    return 1 + 2\n\nclass S:\n    pass\n"
            };
            let run = |cap: u64| {
                let (v, _, r) =
                    Parsers::new().parse_with(lang, src.as_bytes(), Limits::DEFAULT, |t| {
                        extract_counted(lang, t, src.as_bytes(), cap)
                    });
                assert_eq!(v, Verdict::Clean);
                r.expect("ran")
            };
            let (full, n) = run(1_000_000);
            assert!(full.is_some() && n >= 3, "{lang:?} {n}");
            let (exact, n_exact) = run(n);
            assert_eq!(exact, full, "{lang:?}");
            assert_eq!(n_exact, n);
            let (short, n_short) = run(n - 1);
            assert_eq!(short, None, "{lang:?}");
            assert_eq!(n_short, n - 1, "the count stops at the cap");
            let (none, n_zero) = run(0);
            assert_eq!((none, n_zero), (None, 0), "{lang:?}");
        }
    }

    /// Hostile shapes on a 256 KiB stack: a 524,277-deep `1+1+...`, 500,000 nested
    /// parentheses, and 1,048,576 `;`. Each parses clean and gives facts, with
    /// the node count at most `walk_cap` (the worst rate measured is 2.0 per
    /// byte). A recursive walk would overflow the stack. No clock: the bound is
    /// the counter (I5).
    #[test]
    fn deep_and_wide_inputs_extract_on_a_small_stack() {
        const DEEP_RS: usize = 524_277;
        const DEEP_PY: usize = 524_287;
        let chain = |prefix: &str, unit: &str, n: usize, last: &str, suffix: &str| {
            format!("{prefix}{}{last}{suffix}", unit.repeat(n)).into_bytes()
        };
        let parens = {
            let n = 500_000;
            format!(
                "fn f() {{ let x = {}1{}; }}\n",
                "(".repeat(n),
                ")".repeat(n)
            )
            .into_bytes()
        };
        let cases: [(&'static str, Language, Vec<u8>); 4] = [
            (
                "rs 1+1",
                Language::Rust,
                chain("fn f() { let x = ", "1+", DEEP_RS, "1", "; }\n"),
            ),
            ("rs parens", Language::Rust, parens),
            ("rs ;", Language::Rust, vec![b';'; 1024 * 1024]),
            (
                "py 1+1",
                Language::Python,
                chain("", "1+", DEEP_PY, "1", "\n"),
            ),
        ];
        for (what, lang, src) in cases {
            assert!(src.len() <= 1024 * 1024, "{what}");
            let len = src.len();
            let h = std::thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn(move || {
                    let cap = walk_cap(len);
                    let (v, _, r) = Parsers::new().parse_with(lang, &src, Limits::DEFAULT, |t| {
                        extract_counted(lang, t, &src, cap)
                    });
                    (v, r, cap)
                })
                .expect("spawns");
            let (v, r, cap) = h
                .join()
                .unwrap_or_else(|_| panic!("{what}: stack overflow"));
            assert_eq!(v, Verdict::Clean, "{what}");
            let (facts, nodes) = r.expect("ran");
            assert!(nodes <= cap, "{what}: {nodes} > {cap}");
            let facts = facts.unwrap_or_else(|| panic!("{what}: no facts at {nodes} nodes"));
            assert!(!facts.children.is_empty(), "{what}");
            assert_eq!(facts.tokens.is_some(), lang == Language::Rust, "{what}");
        }
    }
}
