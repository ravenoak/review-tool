//! Symbol facts read from the tree of a clean parse (R75, ADR 0025).
//!
//! RED stubs: `collect_counted` finds nothing and `class_of` says `NoEdge`, so
//! every test below fails until the walk is written.
use std::ops::Range;

use tree_sitter::Tree;

use super::language::Language;

/// The longest name, in bytes, that a definition or a record may have (R75). A
/// longer one is skipped: it can never be a changed name.
pub(crate) const MAX_NAME_BYTES: usize = 256;

/// The most definitions of one side (R75). Past it the side has no symbols.
pub(crate) const MAX_DEFS_PER_FILE: usize = 100_000;

/// `Ident::enclosing` for an identifier that lies outside every definition.
pub(crate) const NO_ENCLOSING: u32 = u32::MAX;

/// What a definition is (R75, R77).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SymKind {
    Function,
    Struct,
    Enum,
    Union,
    Trait,
    Type,
    Const,
    Static,
    Macro,
    Module,
    Class,
}

/// One definition (R75).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Def {
    pub kind: SymKind,
    /// The bytes of the name in the source, without a Rust `r#` prefix.
    pub name: Range<u32>,
    pub start_byte: u32,
    pub end_byte: u32,
    /// The 0-based rows of the first and last line of the definition.
    pub first_row: u32,
    pub last_row: u32,
    /// How many lines the header has: from the first line to the line that holds
    /// the opening of the body (Rust: its `{` or `(`; Python: its `:`). All the
    /// lines of a definition without a body.
    pub header_rows: u32,
}

/// What an identifier is, for `uses` (R78).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Never an edge: a name being defined or bound, a field not called.
    NoEdge,
    /// A method or attribute call.
    Member,
    /// A call, a type position, an import, a path segment, a decorator, a macro call.
    Path,
    /// Everything else: macro token trees, value uses.
    Other,
}

/// One identifier leaf (R75). 16 bytes. The hash is only a filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ident {
    pub hash: u32,
    pub start: u32,
    pub enclosing: u32,
    /// At most `MAX_NAME_BYTES`: a longer identifier gets no record.
    pub len: u16,
    pub class: Class,
}

/// The symbols of one side of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Symbols {
    pub defs: Vec<Def>,
    pub idents: Vec<Ident>,
    /// A definition had no name or a name over `MAX_NAME_BYTES`.
    pub names_skipped: bool,
}

/// Where an identifier leaf sits, by the grammar's names (R78).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Site<'a> {
    pub leaf: &'a str,
    pub field: &'a str,
    pub parent: &'a str,
    pub parent_field: &'a str,
    pub grand: &'a str,
}

/// The class of an identifier leaf (R78).
pub(crate) fn class_of(_lang: Language, _site: &Site) -> Class {
    Class::NoEdge
}

/// The kind names and field names the class table names, for the test that pins
/// them against the grammars.
#[cfg(test)]
fn table_names(_lang: Language) -> (&'static [&'static str], &'static [&'static str]) {
    (&[], &[])
}

/// The symbols of a clean tree, and whether the index was cut at `max_idents`,
/// or `None` when the walk passes `cap` nodes or finds too many definitions.
pub(crate) fn collect(
    lang: Language,
    tree: &Tree,
    src: &[u8],
    cap: u64,
    max_idents: usize,
) -> Option<(Symbols, bool)> {
    collect_counted(lang, tree, src, cap, max_idents).0
}

/// `collect`, and the number of nodes visited, so a test can hold it to the cap.
pub(crate) fn collect_counted(
    _lang: Language,
    _tree: &Tree,
    _src: &[u8],
    _cap: u64,
    _max_idents: usize,
) -> (Option<(Symbols, bool)>, u64) {
    (None, 0)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::model::facts::walk_cap;
    use crate::parse::{Limits, Parsers, Verdict};

    const MIB: usize = 1024 * 1024;

    /// Parses `src` (it must be clean) and collects.
    fn run(
        lang: Language,
        src: &[u8],
        cap: u64,
        max_idents: usize,
    ) -> (Option<(Symbols, bool)>, u64) {
        let (v, _, r) = Parsers::new().parse_with(lang, src, Limits::DEFAULT, |t| {
            collect_counted(lang, t, src, cap, max_idents)
        });
        assert_eq!(v, Verdict::Clean, "{}", clip(src));
        r.expect("the closure ran")
    }

    fn clip(src: &[u8]) -> String {
        String::from_utf8_lossy(&src[..src.len().min(200)]).into_owned()
    }

    /// The symbols of `src` with every cap out of the way.
    fn symbols(lang: Language, src: &str) -> Symbols {
        let (got, _) = run(lang, src.as_bytes(), walk_cap(src.len()), usize::MAX);
        let (s, cut) = got.unwrap_or_else(|| panic!("no symbols: {src}"));
        assert!(!cut);
        s
    }

    fn text(src: &str, r: Range<usize>) -> &str {
        src.get(r).expect("in range")
    }

    fn name_of<'a>(src: &'a str, d: &Def) -> &'a str {
        text(src, d.name.start as usize..d.name.end as usize)
    }

    /// Each definition as its kind and name, in the order the walk finds them.
    fn defs<'a>(src: &'a str, s: &Symbols) -> Vec<(SymKind, &'a str)> {
        s.defs.iter().map(|d| (d.kind, name_of(src, d))).collect()
    }

    fn ident_text<'a>(src: &'a str, i: &Ident) -> &'a str {
        text(src, i.start as usize..i.start as usize + usize::from(i.len))
    }

    /// The classes of every identifier whose text is `name`.
    fn classes(lang: Language, src: &str, name: &str) -> Vec<Class> {
        let s = symbols(lang, src);
        s.idents
            .iter()
            .filter(|i| ident_text(src, i) == name)
            .map(|i| i.class)
            .collect()
    }

    /// The name of the definition around the first identifier called `name`.
    fn enclosing_of<'a>(src: &'a str, s: &Symbols, name: &str) -> Option<&'a str> {
        let i = s
            .idents
            .iter()
            .find(|i| ident_text(src, i) == name)
            .unwrap_or_else(|| panic!("no identifier {name}"));
        (i.enclosing != NO_ENCLOSING)
            .then(|| name_of(src, s.defs.get(i.enclosing as usize).expect("a def")))
    }

    const RUST_DEFS: &str = "\
fn free() {}
struct S;
enum E { A }
union U { a: u8 }
trait T { fn sig(&self); fn dflt(&self) {} }
type Al = u8;
const C: u8 = 1;
static ST: u8 = 1;
macro_rules! mm { () => {} }
mod with_body { fn inner() { fn nested() {} } }
mod no_body;
impl S { fn method(&self) {} }
impl T for S { fn m2(&self) {} }
fn r#match() {}
";

    const PY_DEFS: &str = "\
def top(): pass
class K:
    def method(self): pass
    class Inner: pass
@deco
def decorated(): pass
def outer():
    class InFn:
        pass
    def nested(): pass
async def coro(): pass
";

    /// R75's list, one line each: what is a definition and what is not. A trait
    /// method with no body, `mod m;` and an `impl` are not; a Python class in a
    /// function, a decorated function and an `async def` are.
    #[test]
    fn definitions_table() {
        use SymKind::{Class as Cl, Const, Enum, Function as F, Macro, Module, Static, Struct};
        use SymKind::{Trait, Type, Union};
        let rust = symbols(Language::Rust, RUST_DEFS);
        assert_eq!(
            defs(RUST_DEFS, &rust),
            [
                (F, "free"),
                (Struct, "S"),
                (Enum, "E"),
                (Union, "U"),
                (Trait, "T"),
                (F, "dflt"),
                (Type, "Al"),
                (Const, "C"),
                (Static, "ST"),
                (Macro, "mm"),
                (Module, "with_body"),
                (F, "inner"),
                (F, "nested"),
                (F, "method"),
                (F, "m2"),
                (F, "match"),
            ]
        );
        assert!(!rust.names_skipped);
        let py = symbols(Language::Python, PY_DEFS);
        assert_eq!(
            defs(PY_DEFS, &py),
            [
                (F, "top"),
                (Cl, "K"),
                (F, "method"),
                (Cl, "Inner"),
                (F, "decorated"),
                (F, "outer"),
                (Cl, "InFn"),
                (F, "nested"),
                (F, "coro"),
            ]
        );
        assert!(!py.names_skipped);
    }

    /// A definition's rows are its own lines, and `header_rows` ends at the line
    /// that holds the opening of the body. CRLF does not move a row.
    #[test]
    fn rows_and_header_rows() {
        let rs = "fn a(\n    x: u8,\n) -> u8 {\n    x\n}\nstruct S;\nstruct T {\n    a: u8,\n}\n";
        let s = symbols(Language::Rust, rs);
        let rows: Vec<_> = s
            .defs
            .iter()
            .map(|d| (name_of(rs, d), d.first_row, d.last_row, d.header_rows))
            .collect();
        assert_eq!(rows, [("a", 0, 4, 3), ("S", 5, 5, 1), ("T", 6, 8, 1)]);
        let py = "def a(\n    x,\n):\n    return x\nclass K: pass\n";
        let s = symbols(Language::Python, py);
        let rows: Vec<_> = s
            .defs
            .iter()
            .map(|d| (name_of(py, d), d.first_row, d.last_row, d.header_rows))
            .collect();
        assert_eq!(rows, [("a", 0, 3, 3), ("K", 4, 4, 1)]);
        let crlf = "fn a() {\r\n}\r\nfn b() {}\r\n";
        let s = symbols(Language::Rust, crlf);
        let rows: Vec<_> = s
            .defs
            .iter()
            .map(|d| (d.first_row, d.last_row, d.header_rows))
            .collect();
        assert_eq!(rows, [(0, 1, 1), (2, 2, 1)]);
    }

    /// A name is its exact bytes: the NFC and NFD spellings of one word are two
    /// names (R78).
    #[test]
    fn names_are_exact_bytes() {
        for lang in [Language::Rust, Language::Python] {
            let nfc = "caf\u{e9}";
            let nfd = "cafe\u{301}";
            let src = match lang {
                Language::Rust => format!("fn {nfc}() {{}}\nfn {nfd}() {{}}\n"),
                Language::Python => format!("def {nfc}(): pass\ndef {nfd}(): pass\n"),
            };
            let s = symbols(lang, &src);
            let names: Vec<_> = s.defs.iter().map(|d| name_of(&src, d)).collect();
            assert_eq!(names, [nfc, nfd], "{lang:?}");
            assert_ne!(names[0].as_bytes(), names[1].as_bytes());
            let hashes: Vec<_> = s.idents.iter().map(|i| i.hash).collect();
            assert_eq!(hashes.len(), 2, "{lang:?}");
            assert_ne!(hashes[0], hashes[1], "{lang:?}");
        }
    }

    /// `r#match` is the name `match`, in a definition and in a use, and its hash
    /// is the hash of the plain name.
    #[test]
    fn a_raw_identifier_loses_its_prefix() {
        let src = "fn r#match() { r#match(); r#async(); match_(); }\n";
        let s = symbols(Language::Rust, src);
        assert_eq!(defs(src, &s), [(SymKind::Function, "match")]);
        let names: Vec<_> = s.idents.iter().map(|i| ident_text(src, i)).collect();
        assert_eq!(names, ["match", "match", "async", "match_"]);
        assert_eq!(s.idents[0].hash, s.idents[1].hash);
        assert_ne!(s.idents[1].hash, s.idents[3].hash);
    }

    /// A name of 256 bytes is kept. One of 257 is not a definition and is not
    /// recorded, and the side says a name was skipped.
    #[test]
    fn a_name_over_256_bytes_is_skipped_and_flagged() {
        for lang in [Language::Rust, Language::Python] {
            let def = |name: &str| match lang {
                Language::Rust => format!("fn {name}() {{}}\nfn ok() {{}}\n"),
                Language::Python => format!("def {name}(): pass\ndef ok(): pass\n"),
            };
            let at = "a".repeat(MAX_NAME_BYTES);
            let src = def(&at);
            let s = symbols(lang, &src);
            assert_eq!(
                defs(&src, &s),
                [(SymKind::Function, &at[..]), (SymKind::Function, "ok")]
            );
            assert!(!s.names_skipped, "{lang:?}");
            assert_eq!(s.idents.len(), 2, "{lang:?}");
            let over = "a".repeat(MAX_NAME_BYTES + 1);
            let src = def(&over);
            let s = symbols(lang, &src);
            assert_eq!(defs(&src, &s), [(SymKind::Function, "ok")], "{lang:?}");
            assert!(s.names_skipped, "{lang:?}");
            assert_eq!(s.idents.len(), 1, "no record for a name over the cap");
            // A multi-byte name is measured in bytes.
            let wide = "\u{e9}".repeat(MAX_NAME_BYTES / 2 + 1);
            let s = symbols(lang, &def(&wide));
            assert!(s.names_skipped, "{lang:?}: {} bytes", wide.len());
        }
    }

    /// A 1 MiB identifier is parsed, gives no definition and no record, and the
    /// walk stays linear.
    #[test]
    fn a_1_mib_identifier_gives_no_definition_and_no_record() {
        for lang in [Language::Rust, Language::Python] {
            let name = "a".repeat(MIB - 64);
            let src = match lang {
                Language::Rust => format!("fn {name}() {{}}\n"),
                Language::Python => format!("def {name}(): pass\n"),
            };
            let (got, nodes) = run(lang, src.as_bytes(), walk_cap(src.len()), usize::MAX);
            let (s, _) = got.expect("symbols");
            assert!(s.defs.is_empty(), "{lang:?}");
            assert!(s.idents.is_empty(), "{lang:?}");
            assert!(s.names_skipped, "{lang:?}");
            assert!(nodes < 100, "{lang:?}: {nodes}");
        }
    }

    /// Control characters in a string or a comment are not names and break
    /// nothing. Bytes that are not UTF-8 never reach the walk: the parser refuses
    /// them first.
    #[test]
    fn control_characters_are_text_and_non_utf8_never_reaches_the_walk() {
        let src = "fn f() { let _ = \"a\u{1}\u{7f}b\"; g(); } // \u{7}\u{1b}[0m\n";
        let s = symbols(Language::Rust, src);
        assert_eq!(defs(src, &s), [(SymKind::Function, "f")]);
        let names: Vec<_> = s.idents.iter().map(|i| ident_text(src, i)).collect();
        assert_eq!(names, ["f", "g"]);
        let bad = b"fn f() {}\n// \xff\xfe\n";
        let (v, _, r) = Parsers::new().parse_with(Language::Rust, bad, Limits::DEFAULT, |t| {
            collect(Language::Rust, t, bad, walk_cap(bad.len()), usize::MAX)
        });
        assert_ne!(v, Verdict::Clean);
        assert!(r.is_none(), "the closure did not run");
    }

    /// The enclosing definition is the innermost one that is still open. An
    /// identifier that starts where a definition ends is outside it (`end <=
    /// start` pops), and one outside every definition has none.
    #[test]
    fn enclosing_is_the_innermost_open_definition() {
        let rs = "use x::y;\nfn a(){fn b(){inb();}f();}\nstruct S;\nconst C: u8 = g();\nfn d() { h(); }\n";
        let s = symbols(Language::Rust, rs);
        for (name, want) in [
            ("x", None),
            ("inb", Some("b")),
            ("f", Some("a")),
            ("g", Some("C")),
            ("h", Some("d")),
        ] {
            assert_eq!(enclosing_of(rs, &s, name), want, "{name}");
        }
        let py = "def a():\n    def b():\n        inb()\n    f()\nclass K:\n    def m(self):\n        g()\nh()\n";
        let s = symbols(Language::Python, py);
        for (name, want) in [
            ("inb", Some("b")),
            ("f", Some("a")),
            ("g", Some("m")),
            ("h", None),
        ] {
            assert_eq!(enclosing_of(py, &s, name), want, "{name}");
        }
    }

    /// A side with a clean parse and more than 100,000 definitions has no symbols.
    #[test]
    fn more_than_100000_definitions_give_no_symbols() {
        let at = "fn a(){}\n".repeat(MAX_DEFS_PER_FILE);
        let (got, _) = run(
            Language::Rust,
            at.as_bytes(),
            walk_cap(at.len()),
            usize::MAX,
        );
        assert_eq!(got.expect("at the cap").0.defs.len(), MAX_DEFS_PER_FILE);
        let over = "fn a(){}\n".repeat(MAX_DEFS_PER_FILE + 1);
        let (got, _) = run(
            Language::Rust,
            over.as_bytes(),
            walk_cap(over.len()),
            usize::MAX,
        );
        assert_eq!(got, None);
    }

    /// A walk that would pass the cap gives no symbols, and the count never
    /// passes the cap. With the cap at the exact count the walk completes.
    #[test]
    fn a_side_over_the_walk_cap_has_no_symbols() {
        for (lang, src) in [
            (Language::Rust, "fn f() { let x = 1 + 2; }\nstruct S;\n"),
            (
                Language::Python,
                "def f():\n    return 1 + 2\n\nclass S:\n    pass\n",
            ),
        ] {
            let go = |cap: u64| run(lang, src.as_bytes(), cap, usize::MAX);
            let (full, n) = go(1_000_000);
            assert!(full.is_some() && n >= 3, "{lang:?} {n}");
            let (exact, n_exact) = go(n);
            assert_eq!(exact, full, "{lang:?}");
            assert_eq!(n_exact, n);
            let (short, n_short) = go(n - 1);
            assert_eq!(short, None, "{lang:?}");
            assert_eq!(n_short, n - 1, "the count stops at the cap");
            assert_eq!(go(0), (None, 0), "{lang:?}");
        }
    }

    /// An index of 1,000 records of a 1 MiB file: the first 1,000 identifiers in
    /// walk order are kept, the definitions are not cut, and the cut is reported.
    /// One record fewer than the count is a cut; the exact count is not.
    #[test]
    fn the_index_stops_at_the_record_cap() {
        let big = format!("fn g() {{{}}}\n", "f();".repeat(250_000));
        assert!(big.len() <= MIB);
        let (got, _) = run(Language::Rust, big.as_bytes(), walk_cap(big.len()), 1000);
        let (s, cut) = got.expect("symbols");
        assert_eq!(s.idents.len(), 1000);
        assert!(cut);
        assert_eq!(s.defs.len(), 1, "the definitions are still found");
        assert_eq!(ident_text(&big, &s.idents[0]), "g");
        let small = "fn g() { f(); f(); }\n";
        let go = |max: usize| {
            let (got, _) = run(Language::Rust, small.as_bytes(), walk_cap(small.len()), max);
            let (s, cut) = got.expect("symbols");
            (s.idents.len(), s.defs.len(), cut)
        };
        assert_eq!(go(3), (3, 1, false));
        assert_eq!(go(2), (2, 1, true));
        assert_eq!(go(0), (0, 1, true));
    }

    /// Each class of R78 in each language, one case per rule, on real source. The
    /// name is `tgt`, and every identifier of that name in the case has the class.
    /// A misspelled kind or field name in the table would fail its row.
    #[test]
    fn class_table_rust_and_python() {
        use Class::{Member, NoEdge, Other, Path};
        let rust: &[(&str, &str, Class)] = &[
            ("def name", "fn tgt() {}", NoEdge),
            ("struct name", "struct tgt;", NoEdge),
            ("enum variant", "enum E { tgt }", NoEdge),
            ("mod name", "mod tgt {}", NoEdge),
            ("const name", "const tgt: u8 = 1;", NoEdge),
            ("field decl", "struct S { tgt: u8 }", NoEdge),
            ("field read", "fn f(x: S) { let _ = x.tgt; }", NoEdge),
            ("field write", "fn f(x: S) { x.tgt = 1; }", NoEdge),
            ("field init", "fn f() { let _ = S { tgt: 1 }; }", NoEdge),
            (
                "shorthand init",
                "fn f(tgt: u8) { let _ = S { tgt }; }",
                NoEdge,
            ),
            ("field pattern", "fn f(s: S) { let S { tgt } = s; }", NoEdge),
            ("let binding", "fn f() { let tgt = 1; }", NoEdge),
            ("parameter", "fn f(tgt: u8) {}", NoEdge),
            ("closure param", "fn f() { let _ = |tgt| 1; }", NoEdge),
            (
                "match binding",
                "fn f(x: u8) { match x { tgt => {} } }",
                NoEdge,
            ),
            ("for binding", "fn f(x: V) { for tgt in x {} }", NoEdge),
            ("lifetime", "fn f<'tgt>(x: &'tgt u8) {}", NoEdge),
            ("label", "fn f() { 'tgt: loop { break 'tgt; } }", NoEdge),
            ("generic param", "fn f<tgt>() {}", NoEdge),
            ("use alias", "use a::b as tgt;", NoEdge),
            ("method call", "fn f(x: S) { x.tgt(); }", Member),
            ("turbofish method", "fn f(x: S) { x.tgt::<u8>(); }", Member),
            ("chained method", "fn f(x: S) { x.a().tgt(); }", Member),
            ("free call", "fn f() { tgt(); }", Path),
            ("path call, first", "fn f() { tgt::new(); }", Path),
            ("path call, last", "fn f() { S::tgt(); }", Path),
            ("generic call", "fn f() { tgt::<u8>(); }", Path),
            ("type position", "fn f(x: tgt) {}", Path),
            ("type argument", "fn f(x: Vec<tgt>) {}", Path),
            ("trait bound", "fn f<T: tgt>() {}", Path),
            ("use, last", "use a::tgt;", Path),
            ("use, first", "use tgt::a;", Path),
            ("use list", "use a::{tgt, b};", Path),
            ("impl target", "impl tgt {}", Path),
            ("impl for", "impl Tr for tgt {}", Path),
            ("macro call", "fn f() { tgt!(); }", Path),
            ("attribute", "#[tgt] fn f() {}", Path),
            ("struct literal", "fn f() { let _ = tgt { a: 1 }; }", Path),
            (
                "tuple struct pattern",
                "fn f(x: u8) { match x { tgt(a) => {} } }",
                Path,
            ),
            ("macro token tree", "fn f() { m!(tgt); }", Other),
            ("derive token tree", "#[derive(tgt)] struct S;", Other),
            ("value use", "fn f() { let _ = tgt; }", Other),
            ("argument", "fn f() { g(tgt); }", Other),
            ("field base", "fn f() { let _ = tgt.a; }", Other),
            ("operand", "fn f() { let _ = tgt + 1; }", Other),
        ];
        let python: &[(&str, &str, Class)] = &[
            ("def name", "def tgt(): pass", NoEdge),
            ("class name", "class tgt: pass", NoEdge),
            ("parameter", "def f(tgt): pass", NoEdge),
            ("typed parameter", "def f(tgt: int): pass", NoEdge),
            ("default parameter", "def f(tgt=1): pass", NoEdge),
            ("splat parameter", "def f(*tgt): pass", NoEdge),
            ("lambda parameter", "x = lambda tgt: 1", NoEdge),
            ("keyword argument", "f(tgt=1)", NoEdge),
            ("module binding", "tgt = 1", NoEdge),
            ("local binding", "def f():\n    tgt = 1", NoEdge),
            ("augmented binding", "tgt += 1", NoEdge),
            ("tuple binding", "a, tgt = x", NoEdge),
            ("for binding", "for tgt in x: pass", NoEdge),
            ("comprehension binding", "y = [1 for tgt in x]", NoEdge),
            ("with alias", "with a as tgt: pass", NoEdge),
            ("except alias", "try: pass\nexcept E as tgt: pass", NoEdge),
            ("import alias", "import a as tgt", NoEdge),
            ("global", "def f():\n    global tgt", NoEdge),
            ("walrus", "y = (tgt := 1)", NoEdge),
            ("attribute read", "y = a.tgt", NoEdge),
            ("attribute write", "a.tgt = 1", NoEdge),
            ("method call", "a.tgt()", Member),
            ("chained method call", "a.b.tgt(1)", Member),
            ("free call", "tgt()", Path),
            ("annotation", "def f(x: tgt): pass", Path),
            ("return annotation", "def f() -> tgt: pass", Path),
            ("variable annotation", "x: tgt = 1", Path),
            ("decorator", "@tgt\ndef f(): pass", Path),
            ("decorator call", "@tgt(1)\ndef f(): pass", Path),
            ("decorator attribute", "@a.tgt\ndef f(): pass", Path),
            ("import", "import tgt", Path),
            ("import from, module", "from tgt import a", Path),
            ("import from, name", "from a import tgt", Path),
            ("import dotted", "import a.tgt", Path),
            ("base class", "class C(tgt): pass", Path),
            ("value use", "x = tgt", Other),
            ("argument", "f(tgt)", Other),
            ("keyword value", "f(a=tgt)", Other),
            ("attribute base", "y = tgt.a", Other),
            ("return value", "def f():\n    return tgt", Other),
            ("operand", "y = tgt + 1", Other),
        ];
        for (lang, table) in [(Language::Rust, rust), (Language::Python, python)] {
            for &(what, src, want) in table {
                let src = format!("{src}\n");
                let got = classes(lang, &src, "tgt");
                assert!(!got.is_empty(), "{lang:?} {what}: no identifier in {src}");
                assert!(
                    got.iter().all(|&c| c == want),
                    "{lang:?} {what}: {got:?}, want {want:?}, in {src}"
                );
            }
        }
    }

    /// Every kind name and field name the class table uses is in the grammar the
    /// crate pins (tree-sitter-rust 0.24.2, tree-sitter-python 0.25.0).
    #[test]
    fn the_class_table_names_exist_in_the_grammars() {
        for (lang, ts) in [
            (
                Language::Rust,
                tree_sitter::Language::new(tree_sitter_rust::LANGUAGE),
            ),
            (
                Language::Python,
                tree_sitter::Language::new(tree_sitter_python::LANGUAGE),
            ),
        ] {
            let (kinds, fields) = table_names(lang);
            assert!(!kinds.is_empty() && !fields.is_empty(), "{lang:?}");
            for k in kinds {
                assert_ne!(ts.id_for_node_kind(k, true), 0, "{lang:?}: no kind {k}");
            }
            for f in fields {
                assert!(ts.field_id_for_name(f).is_some(), "{lang:?}: no field {f}");
            }
        }
    }

    /// Runs the closure on a worker with a time limit.
    fn within<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        // Measured on a debug build, M1 Max: under 3 s for each case. The limit
        // is 20 times that, to catch a quadratic walk (30,000 nested modules and
        // 30,000 uses is 900 million steps with a parent climb) and not a busy
        // machine.
        review_testkit::with_timeout(Duration::from_secs(60), what, f)
    }

    /// Deep nesting followed by many flat uses is linear: the node count is at
    /// most `walk_cap`, the stack of open definitions is popped as it goes, and
    /// the call returns inside a time limit. A walk that climbed with `parent`
    /// for each use would take hundreds of millions of steps.
    #[test]
    fn the_walk_is_linear_on_deep_nesting() {
        let rust_mods = format!(
            "{}{}{}",
            "mod a {".repeat(30_000),
            "}".repeat(30_000),
            "const C: u8 = f();\n".repeat(30_000)
        );
        let py_classes = {
            let mut s = String::new();
            for i in 0..500 {
                s.push_str(&" ".repeat(i));
                s.push_str("class A:\n");
            }
            s.push_str(&" ".repeat(500));
            s.push_str("pass\n");
            s.push_str(&"f()\n".repeat(200_000));
            s
        };
        let rust_calls = format!(
            "const C: u8 = {}{};\n",
            "f(".repeat(20_000),
            ")".repeat(20_000)
        );
        let py_calls = format!("{}{}\n", "f(".repeat(20_000), ")".repeat(20_000));
        // (what, language, source, definitions, `f` identifiers, kind of the
        // definition around each `f`)
        let cases: Vec<(&str, Language, String, usize, usize, Option<SymKind>)> = vec![
            (
                "rs mods",
                Language::Rust,
                rust_mods,
                60_000,
                30_000,
                Some(SymKind::Const),
            ),
            (
                "py classes",
                Language::Python,
                py_classes,
                500,
                200_000,
                None,
            ),
            (
                "rs f(f(",
                Language::Rust,
                rust_calls,
                1,
                20_000,
                Some(SymKind::Const),
            ),
            ("py f(f(", Language::Python, py_calls, 0, 20_000, None),
        ];
        for (what, lang, src, n_defs, n_f, around) in cases {
            assert!(src.len() <= MIB, "{what}: {}", src.len());
            let len = src.len();
            let (found, defs, nodes) = within(what, move || {
                let (got, nodes) = run(lang, src.as_bytes(), walk_cap(len), usize::MAX);
                let (s, cut) = got.expect("symbols");
                assert!(!cut);
                // `f` is the one name of one byte that is not `C`, `a` or `A`.
                let found: Vec<_> = s
                    .idents
                    .iter()
                    .filter(|i| i.len == 1 && src.as_bytes()[i.start as usize] == b'f')
                    .map(|i| {
                        (i.enclosing != NO_ENCLOSING).then(|| s.defs[i.enclosing as usize].kind)
                    })
                    .collect();
                (found, s.defs.len(), nodes)
            });
            assert!(nodes <= walk_cap(len), "{what}: {nodes} nodes");
            assert_eq!(defs, n_defs, "{what}");
            assert_eq!(found.len(), n_f, "{what}");
            assert!(found.iter().all(|k| *k == around), "{what}");
        }
    }

    /// `symbols.rs` never asks a node for its parent or a sibling: those climb
    /// from the root, so a deep tree makes a walk quadratic. The needles are
    /// built here so this file does not contain them.
    #[test]
    fn no_parent_calls() {
        let src = include_str!("symbols.rs");
        for needle in [
            concat!(".par", "ent("),
            concat!(".prev_", "sibling("),
            concat!(".next_", "sibling("),
            concat!(".prev_named_", "sibling("),
            concat!(".next_named_", "sibling("),
        ] {
            assert!(!src.contains(needle), "symbols.rs calls {needle}");
        }
    }

    #[test]
    fn an_ident_record_is_16_bytes() {
        assert_eq!(std::mem::size_of::<Ident>(), 16);
    }
}
