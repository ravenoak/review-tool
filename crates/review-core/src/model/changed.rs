//! Changed symbols: which definitions a file's hunks change (R76, ADR 0025).
//!
//! The input is the `Symbols` of each side that parsed clean and the line
//! ranges of the file's hunks on both sides. The output says, for each changed
//! definition, which hunks changed it and how sure that link is (`Via`).
//!
//! RED: the function returns no symbols.
use super::language::Language;
use super::moves::Side;
use super::symbols::Symbols;

/// How a hunk is tied to a definition (R76, R77). `Overlap` is a fact of the
/// parse: the hunk lies on the definition's own lines. `Header` and
/// `Decoration` are rules, so the `defines` edge made from them is approximate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    Overlap,
    Header,
    Decoration,
}

/// What happened to a changed definition (R76).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SymState {
    Added,
    Removed,
    Modified,
}

/// The line ranges of one hunk of a file, on both sides, 0-based. A side with
/// `len` 0 has no lines in the hunk; `start` is then the insertion point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HunkRange {
    /// The hunk's number in the file's own list.
    pub index: u32,
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
}

/// One changed definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Changed {
    /// The index in `Symbols::defs` of `side`.
    pub def: u32,
    /// `Added` is the new blob, `Removed` the old one.
    pub side: Side,
    pub state: SymState,
    /// The hunks that changed it, by `HunkRange::index`, in order.
    pub hunks: Vec<(u32, Via)>,
}

/// What `changed_symbols` found: the new-side definitions in definition order,
/// then the removed ones in definition order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    pub changed: Vec<Changed>,
    /// The cap on (hunk, definition) links was reached and later links were
    /// dropped.
    pub cut: bool,
}

/// The changed symbols of one file of the model, kept for the node stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileChanged {
    /// The file's index in the model.
    pub file: u32,
    /// The model's index of the file's first hunk: `Changed::hunks` hold the
    /// file's own numbers.
    pub hunk_base: u32,
    /// Shared by every path that holds the same pair of blobs.
    pub changes: std::rc::Rc<Changes>,
}

/// The most (hunk, definition) links one file may have (R76). Past it no more
/// are made and `Changes::cut` is set. A hunk deep inside definitions that have
/// no body, nested 30,000 deep, ties every one of them.
pub(crate) const MAX_LINKS: usize = 1_000_000;

pub(crate) fn changed_symbols(
    lang: Language,
    old: Option<&Symbols>,
    new: Option<&Symbols>,
    old_src: &[u8],
    new_src: &[u8],
    hunks: &[HunkRange],
) -> Changes {
    let _ = (lang, old, new, old_src, new_src, hunks);
    Changes::default()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::linediff::diff_lines;
    use crate::model::facts::walk_cap;
    use crate::model::symbols::{self, Def, SymKind};
    use crate::parse::{Limits, Parsers, Verdict};

    const RS: Language = Language::Rust;
    const PY: Language = Language::Python;

    /// The symbols of `src`, or `None` if it does not parse clean.
    fn parse(lang: Language, src: &str) -> Option<Symbols> {
        let bytes = src.as_bytes();
        let (verdict, _, got) = Parsers::new().parse_with(lang, bytes, Limits::DEFAULT, |t| {
            symbols::collect(lang, t, bytes, walk_cap(bytes.len()), usize::MAX)
        });
        if verdict != Verdict::Clean {
            return None;
        }
        got.flatten().map(|(s, _)| s)
    }

    /// `(old_start, old_len, new_start, new_len)` of each hunk, numbered in order.
    fn ranges(hunks: &[(u32, u32, u32, u32)]) -> Vec<HunkRange> {
        hunks
            .iter()
            .enumerate()
            .map(|(i, &(os, ol, ns, nl))| HunkRange {
                index: u32::try_from(i).unwrap(),
                old_start: os,
                old_len: ol,
                new_start: ns,
                new_len: nl,
            })
            .collect()
    }

    fn name<'a>(src: &'a str, d: &Def) -> &'a str {
        src.get(d.name.start as usize..d.name.end as usize)
            .expect("a name in range")
    }

    /// One line for each changed definition: side, kind, name, state and the
    /// hunks with their `via`.
    fn render(
        got: &Changes,
        old: Option<&Symbols>,
        new: Option<&Symbols>,
        old_src: &str,
        new_src: &str,
    ) -> Vec<String> {
        got.changed
            .iter()
            .map(|c| {
                let (s, text, side) = match c.side {
                    Side::Added => (new, new_src, "new"),
                    Side::Removed => (old, old_src, "old"),
                };
                let d = s
                    .and_then(|s| s.defs.get(c.def as usize))
                    .expect("a def of that side");
                let hunks: Vec<String> =
                    c.hunks.iter().map(|(h, v)| format!("{h}:{v:?}")).collect();
                format!(
                    "{side} {:?} {} {:?} {}",
                    d.kind,
                    name(text, d),
                    c.state,
                    hunks.join(",")
                )
            })
            .collect()
    }

    /// The changed definitions of `old` to `new` with the hunks given.
    fn table(lang: Language, old: &str, new: &str, hunks: &[(u32, u32, u32, u32)]) -> Vec<String> {
        let (o, n) = (parse(lang, old), parse(lang, new));
        let got = changed_symbols(
            lang,
            o.as_ref(),
            n.as_ref(),
            old.as_bytes(),
            new.as_bytes(),
            &ranges(hunks),
        );
        assert!(!got.cut);
        render(&got, o.as_ref(), n.as_ref(), old, new)
    }

    /// The hunks of the line diff, as `table` takes them.
    fn diff(old: &str, new: &str) -> Vec<(u32, u32, u32, u32)> {
        let to = |x: usize| u32::try_from(x).unwrap();
        diff_lines(old.as_bytes(), new.as_bytes())
            .iter()
            .map(|h| {
                (
                    to(h.old_start),
                    to(h.old_len),
                    to(h.new_start),
                    to(h.new_len),
                )
            })
            .collect()
    }

    /// `table` with the hunks of the line diff.
    fn diffed(lang: Language, old: &str, new: &str) -> Vec<String> {
        table(lang, old, new, &diff(old, new))
    }

    const BODY_OLD: &str = "fn alpha() {\n    one();\n}\nfn beta() {\n    two();\n}\n";
    const BODY_NEW: &str = "fn alpha() {\n    uno();\n}\nfn beta() {\n    two();\n}\n";

    /// A body edit changes the function it is in and nothing else.
    #[test]
    fn changed_table_body_edit() {
        assert_eq!(
            table(RS, BODY_OLD, BODY_NEW, &[(1, 1, 1, 1)]),
            ["new Function alpha Modified 0:Overlap"]
        );
        // The same, through the line diff.
        assert_eq!(
            diffed(RS, BODY_OLD, BODY_NEW),
            ["new Function alpha Modified 0:Overlap"]
        );
    }

    /// Of the definitions a hunk overlaps, the innermost wins: an enclosing
    /// function whose header and first line the hunk does not touch is not
    /// changed (R3 of the spike).
    #[test]
    fn the_innermost_definition_wins() {
        let old = "fn outer() {\n    let a = 1;\n    fn inner() {\n        body();\n    }\n    let b = 2;\n}\n";
        let new = old.replace("body()", "other()");
        assert_eq!(
            table(RS, old, &new, &[(3, 1, 3, 1)]),
            ["new Function inner Modified 0:Overlap"]
        );
        // A hunk in the enclosing function's own body, beside the inner one.
        let new = old.replace("let a = 1", "let a = 2");
        assert_eq!(
            table(RS, old, &new, &[(1, 1, 1, 1)]),
            ["new Function outer Modified 0:Overlap"]
        );
    }

    /// A hunk that covers a whole nested module changes the module and the
    /// function in it.
    #[test]
    fn a_hunk_over_a_whole_module_changes_both() {
        let old = "mod m {\n    fn f() {\n        x();\n    }\n}\nfn tail() {}\n";
        let new = old.replace("x()", "y()");
        assert_eq!(
            table(RS, old, &new, &[(0, 5, 0, 5)]),
            [
                "new Module m Modified 0:Overlap",
                "new Function f Modified 0:Overlap"
            ]
        );
    }

    /// A hunk that touches the first line of an enclosing definition and also
    /// one inside it changes both; the enclosing one is tied by the header rule.
    /// A signature edit of a function with no inner definition is an overlap.
    #[test]
    fn a_header_touch_of_an_enclosing_definition_is_header() {
        let old = "mod m {\n    fn f() {\n        x();\n    }\n}\n";
        let new = old
            .replace("mod m", "pub mod m")
            .replace("fn f()", "pub fn f()");
        assert_eq!(
            table(RS, old, &new, &[(0, 2, 0, 2)]),
            [
                "new Module m Modified 0:Header",
                "new Function f Modified 0:Overlap"
            ]
        );
        // A line of a multi-line signature.
        let old = "fn a(\n    x: u8,\n) -> u8 {\n    x\n}\n";
        let new = old.replace("x: u8", "x: u16");
        assert_eq!(
            table(RS, old, &new, &[(1, 1, 1, 1)]),
            ["new Function a Modified 0:Overlap"]
        );
    }

    /// A hunk in a method does not link its class, and three methods are three
    /// symbols (R3, U4).
    #[test]
    fn a_hunk_in_a_method_does_not_change_its_class() {
        let old = "class K:\n    def one(self):\n        return 1\n    def two(self):\n        return 2\n    def three(self):\n        return 3\n";
        let new = old
            .replace("return 1", "return 10")
            .replace("return 2", "return 20")
            .replace("return 3", "return 30");
        assert_eq!(
            table(PY, old, &new, &[(2, 1, 2, 1)]),
            ["new Function one Modified 0:Overlap"]
        );
        assert_eq!(
            table(PY, old, &new, &[(2, 1, 2, 1), (4, 1, 4, 1), (6, 1, 6, 1)]),
            [
                "new Function one Modified 0:Overlap",
                "new Function two Modified 1:Overlap",
                "new Function three Modified 2:Overlap"
            ]
        );
    }

    /// A comment, an attribute or a decorator directly before a definition
    /// belongs to it, by the decoration rule.
    #[test]
    fn decoration_attaches_to_the_next_definition() {
        let old = "fn a() {}\n\n/// Doc.\n#[inline]\nfn b() {}\n";
        let doc = old.replace("Doc.", "Docs.");
        assert_eq!(
            table(RS, old, &doc, &[(2, 1, 2, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        let attr = old.replace("inline", "inline(never)");
        assert_eq!(
            table(RS, old, &attr, &[(3, 1, 3, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        // Through the line diff.
        assert_eq!(
            diffed(RS, old, &doc),
            ["new Function b Modified 0:Decoration"]
        );
        let old = "def a(): pass\n@deco\ndef b(): pass\n";
        let new = old.replace("@deco", "@deco2");
        assert_eq!(
            table(PY, old, &new, &[(1, 1, 1, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        // A block comment and a comment of the other kind.
        let old = "fn a() {}\n/* note */\nfn b() {}\n";
        let new = old.replace("note", "memo");
        assert_eq!(
            table(RS, old, &new, &[(1, 1, 1, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
    }

    /// A run of blank lines between the decoration and the definition does not
    /// break the attachment, and neither does a hunk of blank lines alone.
    #[test]
    fn a_blank_run_between_decoration_and_definition_attaches() {
        let old = "fn a() {}\n// note\n\n\n\nfn b() {}\n";
        let new = old.replace("note", "memo");
        assert_eq!(
            table(RS, old, &new, &[(1, 1, 1, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        let new = "fn a() {}\n// note\n\nfn b() {}\n";
        assert_eq!(
            table(RS, old, new, &[(2, 2, 2, 0)]),
            ["new Function b Modified 0:Decoration"]
        );
    }

    /// The decoration rule needs only decoration and blank lines to the next
    /// definition, and the hunk itself must be decoration. A comment before
    /// nothing, a comment before code, and an import that is changed right
    /// before a function link no definition.
    #[test]
    fn decoration_stops_at_code() {
        // A comment before nothing.
        let old = "fn a() {}\n// tail\n";
        let new = old.replace("tail", "end");
        assert_eq!(table(RS, old, &new, &[(1, 1, 1, 1)]), Vec::<String>::new());
        // An import between the comment and the function.
        let old = "// note\nuse std::fmt;\nfn b() {}\n";
        let new = old.replace("note", "memo");
        assert_eq!(table(RS, old, &new, &[(0, 1, 0, 1)]), Vec::<String>::new());
        // The hunk is the import: not decoration.
        let new = old.replace("fmt", "io");
        assert_eq!(table(RS, old, &new, &[(1, 1, 1, 1)]), Vec::<String>::new());
    }

    /// A pure deletion changes the definition that strictly contains the
    /// insertion point: not one that starts at it, and not one that ended before.
    #[test]
    fn a_pure_deletion_is_contained_strictly() {
        let old = "fn a() {\n    one();\n    two();\n}\n";
        let new = "fn a() {\n    two();\n}\n";
        assert_eq!(
            table(RS, old, new, &[(1, 1, 1, 0)]),
            ["new Function a Modified 0:Overlap"]
        );
        // The line before a function is deleted: the insertion point is the
        // function's first row, which is not inside it.
        let old = "use x;\nfn a() {\n}\n";
        let new = "fn a() {\n}\n";
        assert_eq!(table(RS, old, new, &[(0, 1, 0, 0)]), Vec::<String>::new());
        // The line after a function: the insertion point is one past its last row.
        let old = "fn a() {\n}\nuse y;\nfn b() {}\n";
        let new = "fn a() {\n}\nfn b() {}\n";
        assert_eq!(table(RS, old, new, &[(2, 1, 2, 0)]), Vec::<String>::new());
        // The last line of a function's body: inside it.
        let old = "fn a() {\n    x();\n    y();\n}\n";
        let new = "fn a() {\n    x();\n}\n";
        assert_eq!(
            table(RS, old, new, &[(2, 1, 2, 0)]),
            ["new Function a Modified 0:Overlap"]
        );
        // A deleted comment directly before a function is decoration of it.
        let old = "// gone\nfn a() {\n}\n";
        let new = "fn a() {\n}\n";
        assert_eq!(
            table(RS, old, new, &[(0, 1, 0, 0)]),
            ["new Function a Modified 0:Decoration"]
        );
    }

    /// A function that is gone is a removed symbol, on the old side; a rename is
    /// a removal and an addition; a new function is added.
    #[test]
    fn removed_renamed_and_added_functions() {
        let old = "fn keep() {}\nfn gone() {\n    x();\n}\n";
        let new = "fn keep() {}\n";
        assert_eq!(
            table(RS, old, new, &[(1, 3, 1, 0)]),
            ["old Function gone Removed 0:Overlap"]
        );
        let old = "fn old_name() {\n    x();\n}\n";
        let new = "fn new_name() {\n    x();\n}\n";
        assert_eq!(
            table(RS, old, new, &[(0, 1, 0, 1)]),
            [
                "new Function new_name Added 0:Overlap",
                "old Function old_name Removed 0:Overlap"
            ]
        );
        let old = "fn a() {}\n";
        let new = "fn a() {}\nfn b() {}\n";
        assert_eq!(
            table(RS, old, new, &[(1, 0, 1, 1)]),
            ["new Function b Added 0:Overlap"]
        );
        // A function edited and one removed: the old-side definition that is
        // still present at the head is not removed.
        let old = "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n";
        let new = "fn a() {\n    z();\n}\n";
        assert_eq!(
            table(RS, old, new, &[(1, 1, 1, 1), (3, 3, 3, 0)]),
            [
                "new Function a Modified 0:Overlap",
                "old Function b Removed 1:Overlap"
            ]
        );
    }

    /// Two definitions of one name are two symbols; a removal needs the name
    /// absent from the whole new side.
    #[test]
    fn two_same_named_functions_are_two_symbols() {
        let old = "impl A {\n    fn new() {\n        1;\n    }\n}\nimpl B {\n    fn new() {\n        2;\n    }\n}\n";
        let new = old.replace("1;", "10;").replace("2;", "20;");
        let got = table(RS, old, &new, &[(2, 1, 2, 1), (7, 1, 7, 1)]);
        assert_eq!(
            got,
            [
                "new Function new Modified 0:Overlap",
                "new Function new Modified 1:Overlap"
            ]
        );
        let (o, n) = (parse(RS, old).unwrap(), parse(RS, &new).unwrap());
        let r = changed_symbols(
            RS,
            Some(&o),
            Some(&n),
            old.as_bytes(),
            new.as_bytes(),
            &ranges(&[(2, 1, 2, 1), (7, 1, 7, 1)]),
        );
        let defs: Vec<u32> = r.changed.iter().map(|c| c.def).collect();
        assert_eq!(defs, [0, 1], "two definitions, two entries");
        // One of the two is deleted: the name is still on the new side.
        let new = "impl A {\n    fn new() {\n        1;\n    }\n}\n";
        assert_eq!(table(RS, old, new, &[(5, 5, 5, 0)]), Vec::<String>::new());
    }

    /// A symbol is the pair (kind, name): a function replaced by a type of the
    /// same name is a removal and an addition.
    #[test]
    fn kind_and_name_decide_the_state() {
        let old = "fn thing() {}\n";
        let new = "struct thing;\n";
        assert_eq!(
            table(RS, old, new, &[(0, 1, 0, 1)]),
            [
                "new Struct thing Added 0:Overlap",
                "old Function thing Removed 0:Overlap"
            ]
        );
    }

    /// A side that is not clean gives no symbols and no claim: a new side that
    /// did not parse gives nothing, not even a removal; an unclean old side makes
    /// every symbol `Modified`; an added file's symbols are `Added` and a deleted
    /// file's are `Removed`.
    #[test]
    fn a_side_that_did_not_parse_makes_no_claim() {
        let old = "fn a() {\n    x();\n}\n";
        let broken = "fn a( {\n    x();\n}\n";
        assert_eq!(parse(RS, broken), None);
        assert_eq!(
            table(RS, old, broken, &[(0, 1, 0, 1)]),
            Vec::<String>::new()
        );
        let new = "fn a() {\n    y();\n}\n";
        assert_eq!(
            table(RS, broken, new, &[(1, 1, 1, 1)]),
            ["new Function a Modified 0:Overlap"]
        );
        assert_eq!(
            table(RS, "", new, &[(0, 0, 0, 3)]),
            ["new Function a Added 0:Overlap"]
        );
        assert_eq!(
            table(RS, old, "", &[(0, 3, 0, 0)]),
            ["old Function a Removed 0:Overlap"]
        );
        // A side that is missing, not just empty: the file was added or deleted.
        let (o, n) = (parse(RS, old).unwrap(), parse(RS, new).unwrap());
        let gone = changed_symbols(
            RS,
            Some(&o),
            None,
            old.as_bytes(),
            b"",
            &ranges(&[(0, 3, 0, 0)]),
        );
        assert_eq!(
            render(&gone, Some(&o), None, old, ""),
            ["old Function a Removed 0:Overlap"]
        );
        let born = changed_symbols(
            RS,
            None,
            Some(&n),
            b"",
            new.as_bytes(),
            &ranges(&[(0, 0, 0, 3)]),
        );
        assert_eq!(
            render(&born, None, Some(&n), "", new),
            ["new Function a Added 0:Overlap"]
        );
    }

    /// CRLF does not move a row or hide a decoration.
    #[test]
    fn crlf_files_give_the_same_answers() {
        let old = "fn a() {}\r\n\r\n/// Doc.\r\nfn b() {\r\n    x();\r\n}\r\n";
        let doc = old.replace("Doc.", "Docs.");
        assert_eq!(
            table(RS, old, &doc, &[(2, 1, 2, 1)]),
            ["new Function b Modified 0:Decoration"]
        );
        let body = old.replace("x()", "y()");
        assert_eq!(
            table(RS, old, &body, &[(4, 1, 4, 1)]),
            ["new Function b Modified 0:Overlap"]
        );
    }

    /// Ranges that are zero, past the end of the file, out of order, overlapping
    /// or at the top of the `u32` range give no panic and no link past the file.
    #[test]
    fn odd_ranges_never_panic() {
        let (o, n) = (parse(RS, BODY_OLD), parse(RS, BODY_NEW));
        let weird: &[(u32, u32, u32, u32)] = &[
            (0, 0, 0, 0),
            (u32::MAX, u32::MAX, u32::MAX, u32::MAX),
            (u32::MAX, 0, u32::MAX, 0),
            (7, 100, 7, 100),
            (1, 1, 1, 1),
            (1, 1, 1, 1),
            (0, u32::MAX, 0, u32::MAX),
            (5, 0, 5, 0),
        ];
        for h in weird {
            let got = changed_symbols(
                RS,
                o.as_ref(),
                n.as_ref(),
                BODY_OLD.as_bytes(),
                BODY_NEW.as_bytes(),
                &ranges(&[*h]),
            );
            for c in &got.changed {
                let defs = match c.side {
                    Side::Added => &n.as_ref().unwrap().defs,
                    Side::Removed => &o.as_ref().unwrap().defs,
                };
                assert!(defs.get(c.def as usize).is_some(), "{h:?}");
            }
        }
        // All together, in an order that is not sorted.
        let all = changed_symbols(
            RS,
            o.as_ref(),
            n.as_ref(),
            BODY_OLD.as_bytes(),
            BODY_NEW.as_bytes(),
            &ranges(weird),
        );
        assert!(!all.cut);
        // Nothing past the file: a hunk after the last row links nothing.
        assert_eq!(
            table(RS, BODY_OLD, BODY_NEW, &[(50, 3, 50, 3)]),
            Vec::<String>::new()
        );
        // No symbols and no source at all.
        let none = changed_symbols(RS, None, None, b"", b"", &ranges(weird));
        assert_eq!(none, Changes::default());
    }

    /// Runs the closure on a worker with a time limit.
    fn within<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        // The same limit as the other 100,000-item tests (15 times a measured
        // debug-build run), to catch a quadratic merge and not a busy machine.
        review_testkit::with_timeout(Duration::from_secs(60), what, f)
    }

    /// `n` one-line functions `fn f{i}() {}`, as symbols and source, built
    /// directly: a parse of 100,000 of them is not what this test is about.
    fn flat(n: usize) -> (Symbols, String) {
        let mut src = String::new();
        let mut defs = Vec::with_capacity(n);
        for i in 0..n {
            let at = src.len();
            let line = format!("fn f{i}() {{}}\n");
            let name_start = at + 3;
            let name_end = name_start + line.len() - 3 - "() {}\n".len();
            src.push_str(&line);
            defs.push(Def {
                kind: SymKind::Function,
                name: u32::try_from(name_start).unwrap()..u32::try_from(name_end).unwrap(),
                start_byte: u32::try_from(at).unwrap(),
                end_byte: u32::try_from(at + line.len() - 1).unwrap(),
                first_row: u32::try_from(i).unwrap(),
                last_row: u32::try_from(i).unwrap(),
                header_rows: 1,
            });
        }
        let s = Symbols {
            defs,
            idents: Vec::new(),
            names_skipped: false,
        };
        (s, src)
    }

    /// 5,000 hunks against 100,000 definitions, and one hunk over all of them,
    /// stay linear in the sum.
    #[test]
    fn five_thousand_hunks_against_a_hundred_thousand_definitions() {
        within("5,000 hunks, 100,000 defs", || {
            let n = 100_000;
            let (syms, src) = flat(n);
            let hunks: Vec<HunkRange> = (0..5_000u32)
                .map(|i| HunkRange {
                    index: i,
                    old_start: i * 20,
                    old_len: 1,
                    new_start: i * 20,
                    new_len: 1,
                })
                .collect();
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &hunks,
            );
            assert!(!got.cut);
            assert_eq!(got.changed.len(), 5_000);
            assert!(got.changed.iter().enumerate().all(|(k, c)| {
                c.def == u32::try_from(k * 20).unwrap()
                    && c.state == SymState::Modified
                    && c.hunks == [(u32::try_from(k).unwrap(), Via::Overlap)]
            }));
            // One hunk over the whole file: every definition, once.
            let all = [HunkRange {
                index: 0,
                old_start: 0,
                old_len: u32::try_from(n).unwrap(),
                new_start: 0,
                new_len: u32::try_from(n).unwrap(),
            }];
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &all,
            );
            assert_eq!(got.changed.len(), n);
            assert!(got.changed.iter().all(|c| c.hunks.len() == 1));
            // The same hunk against a new side that has none of the old names:
            // 100,000 removed and 100,000 added.
            let (other, other_src) = {
                let (s, text) = flat(n);
                (s, text.replace("fn f", "fn g"))
            };
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&other),
                src.as_bytes(),
                other_src.as_bytes(),
                &all,
            );
            assert_eq!(got.changed.len(), 2 * n);
        });
    }

    /// 30,000 nested modules, then 5,000 hunks on the closing braces: each hunk
    /// changes the innermost module still open, and nothing climbs the stack.
    #[test]
    fn a_deep_nest_is_linear() {
        within("30,000 nested modules", || {
            let depth = 30_000usize;
            let src = format!(
                "{}fn f() {{}}\n{}",
                "mod a {\n".repeat(depth),
                "}\n".repeat(depth)
            );
            let syms = parse(RS, &src).expect("a clean parse");
            assert_eq!(syms.defs.len(), depth + 1);
            let hunks: Vec<HunkRange> = (0..5_000u32)
                .map(|k| {
                    let row = u32::try_from(depth).unwrap() + 1 + k;
                    HunkRange {
                        index: k,
                        old_start: row,
                        old_len: 1,
                        new_start: row,
                        new_len: 1,
                    }
                })
                .collect();
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &hunks,
            );
            assert_eq!(got.changed.len(), 5_000);
            // Hunk `k` is on the closing brace of module `depth - 1 - k`.
            for c in &got.changed {
                let (h, via) = c.hunks[0];
                assert_eq!(via, Via::Overlap);
                assert_eq!(c.def as usize, depth - 1 - h as usize);
            }
            // One hunk on the line of `f` in the middle: `f` alone.
            let one = [HunkRange {
                index: 0,
                old_start: u32::try_from(depth).unwrap(),
                old_len: 1,
                new_start: u32::try_from(depth).unwrap(),
                new_len: 1,
            }];
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &one,
            );
            assert_eq!(got.changed.len(), 1);
            assert_eq!(got.changed[0].def as usize, depth);
        });
    }

    /// Definitions with no body, nested 30,000 deep, have a header that is all
    /// of their lines: a hunk deep inside ties every one of them. The links are
    /// capped, the cap is reported, and the work stays bounded.
    #[test]
    fn the_link_cap_bounds_a_deep_header_chain() {
        within("deep header chain", || {
            let depth = 30_000u32;
            let rows = 2 * depth;
            let defs: Vec<Def> = (0..depth)
                .map(|i| Def {
                    kind: SymKind::Const,
                    name: 0..1,
                    start_byte: i,
                    end_byte: rows - i,
                    first_row: i,
                    last_row: rows - 1 - i,
                    header_rows: rows - 2 * i,
                })
                .collect();
            let syms = Symbols {
                defs,
                idents: Vec::new(),
                names_skipped: false,
            };
            let hunks: Vec<HunkRange> = (0..5_000u32)
                .map(|k| HunkRange {
                    index: k,
                    old_start: depth - 2_500 + k,
                    old_len: 1,
                    new_start: depth - 2_500 + k,
                    new_len: 1,
                })
                .collect();
            let got = changed_symbols(RS, Some(&syms), Some(&syms), b"x", b"x", &hunks);
            assert!(got.cut, "1.4e8 links were asked for");
            let links: usize = got.changed.iter().map(|c| c.hunks.len()).sum();
            assert!(links <= super::MAX_LINKS, "{links} links");
            assert!(links > 0);
        });
    }

    /// 5,000 hunks inside a run of 100,000 blank lines before a function: each
    /// is decoration of that function, and the run is scanned once.
    #[test]
    fn a_hundred_thousand_blank_lines_are_scanned_once() {
        within("100,000 blank lines", || {
            let src = format!("{}fn f() {{}}\n", "\n".repeat(100_000));
            let syms = parse(RS, &src).expect("a clean parse");
            let hunks: Vec<HunkRange> = (0..5_000u32)
                .map(|k| HunkRange {
                    index: k,
                    old_start: k * 20,
                    old_len: 1,
                    new_start: k * 20,
                    new_len: 1,
                })
                .collect();
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &hunks,
            );
            assert_eq!(got.changed.len(), 1);
            let c = &got.changed[0];
            assert_eq!(c.hunks.len(), 5_000);
            assert!(c.hunks.iter().all(|&(_, v)| v == Via::Decoration));
            // The same with every row a comment line and a function after each.
            let src: String = (0..20_000)
                .map(|i| format!("// c{i}\nfn f{i}() {{}}\n"))
                .collect();
            let syms = parse(RS, &src).expect("a clean parse");
            let hunks: Vec<HunkRange> = (0..20_000u32)
                .map(|k| HunkRange {
                    index: k,
                    old_start: 2 * k,
                    old_len: 1,
                    new_start: 2 * k,
                    new_len: 1,
                })
                .collect();
            let got = changed_symbols(
                RS,
                Some(&syms),
                Some(&syms),
                src.as_bytes(),
                src.as_bytes(),
                &hunks,
            );
            assert_eq!(got.changed.len(), 20_000);
            assert!(got.changed.iter().all(|c| c.hunks.len() == 1));
        });
    }
}
