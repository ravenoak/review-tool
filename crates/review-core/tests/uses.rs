//! `uses` edges inside changed files (M1.5b Task 32, R78). Fixtures are
//! synthetic, with invented names.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use review_core::model::Model;
use review_core::model::graph::{
    DocState, EdgeKind, Language, NodeKind, Provenance, SpanSide, SymKind, symbol_id,
};
use review_core::{Options, build_model, check_conservation, escape_text};
use review_testkit::{RepoBuilder, Scenario, TreeEnt, tree_scenario, with_timeout};

use Provenance::{Approximate, Inferred};

fn model_of(s: &Scenario) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

/// The model passes `check`: the independent checks and the recompute.
fn checked(s: &Scenario) -> Model {
    let m = model_of(s);
    check_conservation(s.repo.path(), &m, &Options::default())
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
    m
}

fn two_commits(files: &[(&str, &str, &str)]) -> Scenario {
    let mut repo = RepoBuilder::new();
    for (path, old, _) in files {
        repo.write(path, old.as_bytes());
    }
    let base = repo.commit("base");
    for (path, _, new) in files {
        repo.write(path, new.as_bytes());
    }
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

/// The name of each symbol node, by id.
fn names(m: &Model) -> BTreeMap<&str, &str> {
    m.nodes
        .iter()
        .filter_map(|n| Some((n.id.as_str(), n.symbol.as_ref()?.name.as_str())))
        .collect()
}

/// `(from name, to name, provenance)` of the `uses` edges, sorted.
fn uses(m: &Model) -> Vec<Use> {
    let by_id = names(m);
    let mut v: Vec<_> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Uses)
        .map(|e| {
            (
                by_id[e.from.as_str()].to_owned(),
                by_id[e.to.as_str()].to_owned(),
                e.provenance,
            )
        })
        .collect();
    v.sort();
    v
}

fn uses_edges(m: &Model) -> Vec<&review_core::model::graph::Edge> {
    m.edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Uses)
        .collect()
}

fn edge(from: &str, to: &str, p: Provenance) -> Vec<Use> {
    vec![(from.to_owned(), to.to_owned(), p)]
}

/// `(from name, to name, provenance)`.
type Use = (String, String, Provenance);

/// A case of the table: what it is, the code before `user`, the use, the edges.
type Case4 = (&'static str, &'static str, &'static str, Vec<Use>);

/// A case with no code before `user`.
type Case3 = (&'static str, &'static str, Vec<Use>);

const NONE: Vec<Use> = Vec::new();

// ---- the table ----

/// `tgt` changes (its body); `user` is unchanged and holds `use_`. `extra` goes
/// before `user`.
fn rust_case(extra: &str, use_: &str) -> Model {
    let text =
        |v: u8| format!("fn tgt() -> u8 {{\n    {v}\n}}\n\n{extra}fn user() {{\n    {use_}\n}}\n");
    checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]))
}

/// `Tgt` is a struct that changes; `user` holds `use_`.
fn rust_struct_case(use_: &str) -> Model {
    let text =
        |t: &str| format!("struct Tgt {{\n    a: {t},\n}}\n\nfn user() {{\n    {use_}\n}}\n");
    checked(&two_commits(&[("src/lib.rs", &text("u8"), &text("u16"))]))
}

fn py_case(extra: &str, use_: &str) -> Model {
    let text = |v: u8| format!("def tgt():\n    return {v}\n\n{extra}def user():\n    {use_}\n");
    checked(&two_commits(&[("m.py", &text(1), &text(2))]))
}

/// `Tgt` is a class that changes; `user` holds `use_`.
fn py_class_case(use_: &str) -> Model {
    let text = |v: u8| format!("class Tgt:\n    a = {v}\n\ndef user():\n    {use_}\n");
    checked(&two_commits(&[("m.py", &text(1), &text(2))]))
}

#[test]
fn uses_table_rust() {
    let dup = "mod other {\n    pub fn tgt() {}\n}\n\n";
    let cases: Vec<Case4> = vec![
        ("free call", "", "tgt();", edge("user", "tgt", Approximate)),
        (
            "generic call",
            "",
            "tgt::<u8>();",
            edge("user", "tgt", Approximate),
        ),
        (
            "path call",
            "",
            "m::tgt();",
            edge("user", "tgt", Approximate),
        ),
        (
            "import in a body",
            "",
            "use m::tgt;",
            edge("user", "tgt", Approximate),
        ),
        ("method call", "", "x.tgt();", edge("user", "tgt", Inferred)),
        (
            "turbofish method call",
            "",
            "x.tgt::<u8>();",
            edge("user", "tgt", Inferred),
        ),
        ("field read", "", "let _ = x.tgt;", NONE),
        ("field write", "", "x.tgt = 1;", NONE),
        (
            "the name defined twice",
            dup,
            "tgt();",
            edge("user", "tgt", Inferred),
        ),
        ("a binding", "", "let tgt = 1;", NONE),
        (
            "a binding and a later use",
            "",
            "let tgt = 1;\n    g(tgt);",
            edge("user", "tgt", Inferred),
        ),
        ("a comment", "", "// tgt();", NONE),
        ("a doc comment", "", "/// tgt();\n    let _ = 1;", NONE),
        ("a string", "", "let _ = \"tgt()\";", NONE),
        ("a format capture", "", "println!(\"{tgt}\");", NONE),
        (
            "a macro token tree",
            "",
            "m!(tgt);",
            edge("user", "tgt", Inferred),
        ),
        (
            "a value use",
            "",
            "let _ = tgt;",
            edge("user", "tgt", Inferred),
        ),
        ("an argument", "", "g(tgt);", edge("user", "tgt", Inferred)),
        // A type position cannot name a function (R78).
        (
            "a type position naming a fn",
            "",
            "let _x: Option<tgt> = None;",
            NONE,
        ),
        // The name of the definition around is no use.
        ("a parameter", "", "fn inner(tgt: u8) {}", NONE),
    ];
    for (what, extra, use_, want) in cases {
        let m = rust_case(extra, use_);
        assert_eq!(uses(&m), want, "{what}: {use_}");
        for e in uses_edges(&m) {
            assert_ne!(e.provenance, Provenance::Deterministic, "{what}");
            assert!(!e.evidence.is_empty() && e.evidence_total >= e.evidence.len());
        }
    }
}

#[test]
fn uses_table_rust_types_and_kinds() {
    let cases: Vec<Case3> = vec![
        (
            "a type annotation",
            "let _x: Option<Tgt> = None;",
            edge("user", "Tgt", Approximate),
        ),
        (
            "a struct literal",
            "let _ = Tgt { a: 1 };",
            edge("user", "Tgt", Approximate),
        ),
        (
            "an associated call",
            "Tgt::new();",
            edge("user", "Tgt", Approximate),
        ),
        // A call to a struct is not an edge (R78).
        ("a call to a struct", "Tgt(1);", NONE),
        // A struct and a function are not the same kind: the macro `Tgt!` names
        // only a macro.
        ("a macro call naming a struct", "Tgt!();", NONE),
    ];
    for (what, use_, want) in cases {
        let m = rust_struct_case(use_);
        assert_eq!(uses(&m), want, "{what}: {use_}");
    }
}

#[test]
fn uses_table_python() {
    let dup = "def other():\n    def tgt():\n        pass\n\n";
    let cases: Vec<Case4> = vec![
        ("free call", "", "tgt()", edge("user", "tgt", Approximate)),
        (
            "import in a body",
            "",
            "from m import tgt",
            edge("user", "tgt", Approximate),
        ),
        ("method call", "", "x.tgt()", edge("user", "tgt", Inferred)),
        ("attribute read", "", "y = x.tgt", NONE),
        ("attribute write", "", "x.tgt = 1", NONE),
        (
            "the name defined twice",
            dup,
            "tgt()",
            edge("user", "tgt", Inferred),
        ),
        ("a binding", "", "tgt = 1", NONE),
        (
            "a binding and a later use",
            "",
            "tgt = 1\n    print(tgt)",
            edge("user", "tgt", Inferred),
        ),
        ("a comment", "", "# tgt()", NONE),
        ("a string", "", "y = 'tgt()'", NONE),
        ("the text of an f-string", "", "y = f'tgt is {x}'", NONE),
        // The part of an f-string in braces is code, so it is a use.
        (
            "an expression in an f-string",
            "",
            "y = f'{tgt()}'",
            edge("user", "tgt", Approximate),
        ),
        ("a keyword argument", "", "g(tgt=1)", NONE),
        (
            "a keyword value",
            "",
            "g(a=tgt)",
            edge("user", "tgt", Inferred),
        ),
        ("a parameter", "", "g = lambda tgt: 1", NONE),
        ("a value use", "", "y = tgt", edge("user", "tgt", Inferred)),
        // A type annotation cannot name a function (R78).
        ("an annotation naming a def", "", "y: tgt = 1", NONE),
    ];
    for (what, extra, use_, want) in cases {
        let m = py_case(extra, use_);
        assert_eq!(uses(&m), want, "{what}: {use_}");
    }
    let class_cases: Vec<Case3> = vec![
        ("a call", "Tgt()", edge("user", "Tgt", Approximate)),
        (
            "an annotation",
            "y: Tgt = None",
            edge("user", "Tgt", Approximate),
        ),
        (
            "a base class",
            "class K(Tgt):\n        pass",
            // The class is the definition around its base list.
            edge("K", "Tgt", Approximate),
        ),
        ("a method call", "x.Tgt()", edge("user", "Tgt", Inferred)),
    ];
    for (what, use_, want) in class_cases {
        let m = py_class_case(use_);
        assert_eq!(uses(&m), want, "{what}: {use_}");
    }
}

#[test]
fn a_decorator_on_a_method_is_a_use_of_the_class_around_it() {
    // A decorator is outside the function it decorates, so the definition around
    // it is the class. A decorator at the top of a file has no definition around
    // it and no edge.
    let text = |v: u8| {
        format!(
            "def tgt(f):\n    return {v}\n\nclass K:\n    @tgt\n    def m(self):\n        pass\n\n@tgt\ndef top():\n    pass\n"
        )
    };
    let m = checked(&two_commits(&[("m.py", &text(1), &text(2))]));
    assert_eq!(uses(&m), edge("K", "tgt", Approximate));
}

#[test]
fn a_use_outside_every_definition_is_no_edge() {
    let text = |v: u8| format!("use m::tgt;\n\nfn tgt() -> u8 {{\n    {v}\n}}\n");
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    assert_eq!(uses(&m), NONE);
    let text = |v: u8| format!("def tgt():\n    return {v}\n\ntgt()\nx = tgt\n");
    let m = checked(&two_commits(&[("m.py", &text(1), &text(2))]));
    assert_eq!(uses(&m), NONE);
}

#[test]
fn recursion_is_no_edge() {
    let rs = |v: u8| format!("fn tgt() -> u8 {{\n    {v};\n    tgt()\n}}\n");
    let m = checked(&two_commits(&[("src/lib.rs", &rs(1), &rs(2))]));
    assert_eq!(uses(&m), NONE);
    let py = |v: u8| format!("def tgt():\n    {v}\n    return tgt()\n");
    let m = checked(&two_commits(&[("m.py", &py(1), &py(2))]));
    assert_eq!(uses(&m), NONE);
    // A call from a nested function to the one around it is not recursion.
    let rs = |v: u8| {
        format!("fn tgt() -> u8 {{\n    fn inner() {{\n        tgt();\n    }}\n    {v}\n}}\n")
    };
    let m = checked(&two_commits(&[("src/lib.rs", &rs(1), &rs(2))]));
    assert_eq!(uses(&m), edge("inner", "tgt", Approximate));
}

/// Twenty changed functions named `new`, each calling `new`: a definition's own
/// id is not one of its 16 candidates, so each keeps exactly 16 edges, none to
/// itself.
#[test]
fn a_definition_never_counts_itself_among_its_16_candidates() {
    let text = |v: u8| {
        (0..20)
            .map(|_| format!("fn new() {{ new(); {v}; }}\n"))
            .collect::<String>()
    };
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    let mut per_from: BTreeMap<&str, usize> = BTreeMap::new();
    for e in uses_edges(&m) {
        assert_ne!(e.from, e.to);
        *per_from.entry(e.from.as_str()).or_default() += 1;
    }
    assert_eq!(per_from.len(), 20);
    assert!(per_from.values().all(|&n| n == 16), "{per_from:?}");
    assert_eq!(m.graph.incomplete, ["uses_candidates"]);
}

#[test]
fn a_rename_points_the_uses_of_the_old_name_at_the_removed_symbol() {
    let text = |name: &str| {
        format!("fn {name}() -> u8 {{\n    1\n}}\n\nfn user() {{\n    old_name();\n}}\n")
    };
    let m = checked(&two_commits(&[(
        "src/lib.rs",
        &text("old_name"),
        &text("new_name"),
    )]));
    // `old_name` is gone from the head, so its one use is a guess, not a match.
    assert_eq!(uses(&m), edge("user", "old_name", Inferred));
    let removed = m
        .nodes
        .iter()
        .find(|n| n.symbol.as_ref().is_some_and(|s| s.name == "old_name"))
        .expect("the removed symbol");
    assert_eq!(removed.state, DocState::Removed);
    assert_eq!(removed.symbol.as_ref().expect("fields").side, SpanSide::Old);
}

#[test]
fn a_use_in_the_old_side_is_never_an_edge() {
    // The old `user` called `tgt`; the new one does not. A removed function that
    // called `tgt` is gone.
    let old =
        "fn tgt() -> u8 {\n    1\n}\n\nfn user() {\n    tgt();\n}\n\nfn gone() {\n    tgt();\n}\n";
    let new = "fn tgt() -> u8 {\n    2\n}\n\nfn user() {\n    other();\n}\n";
    let m = checked(&two_commits(&[("src/lib.rs", old, new)]));
    assert_eq!(uses(&m), NONE);
    assert!(
        m.nodes
            .iter()
            .any(|n| n.symbol.as_ref().is_some_and(|s| s.name == "gone")),
        "the removed function is a changed symbol"
    );
}

#[test]
fn a_changed_function_that_calls_a_changed_function_is_an_edge_between_changed_symbols() {
    let text = |v: u8| {
        format!(
            "fn callee() -> u8 {{\n    {v}\n}}\n\nfn caller() -> u8 {{\n    callee() + {v}\n}}\n"
        )
    };
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    assert_eq!(uses(&m), edge("caller", "callee", Approximate));
    // Both ends are changed symbols: no affected node.
    assert!(m.nodes.iter().all(|n| n.kind == NodeKind::ChangedSymbol));
}

#[test]
fn an_affected_symbol_is_a_node_only_when_an_edge_uses_it() {
    let text = |v: u8| {
        format!(
            "fn tgt() -> u8 {{\n    {v}\n}}\n\nfn caller() {{\n    tgt();\n}}\n\nfn idle() {{\n    other();\n}}\n"
        )
    };
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    let affected: Vec<_> = m
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::AffectedSymbol)
        .collect();
    assert_eq!(affected.len(), 1, "{:?}", m.nodes);
    let n = affected[0];
    assert_eq!(n.state, DocState::Unchanged);
    assert_eq!(n.path, "src/lib.rs");
    let f = n.symbol.as_ref().expect("fields");
    assert_eq!(
        (f.name.as_str(), f.symbol_kind, f.lang, f.side),
        ("caller", SymKind::Function, Language::Rust, SpanSide::New)
    );
    assert_eq!((f.start, f.len), (4, 3));
    assert_eq!(
        n.id,
        symbol_id(
            Language::Rust,
            SpanSide::New,
            b"src/lib.rs",
            SymKind::Function,
            b"caller",
            0
        )
    );
    let e = uses_edges(&m);
    assert_eq!(e.len(), 1);
    assert_eq!(
        (e[0].from.as_str(), e[0].kind),
        (n.id.as_str(), EdgeKind::Uses)
    );
}

#[test]
fn an_edge_per_from_to_pair_with_one_span_for_each_site() {
    // `user` calls `tgt` three times and `other` twice: two edges.
    let text = |v: u8| {
        format!(
            "fn tgt() -> u8 {{\n    {v}\n}}\n\nfn other() -> u8 {{\n    {v}\n}}\n\nfn user() {{\n    tgt();\n    tgt();\n    other();\n    tgt(); other();\n}}\n"
        )
    };
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    let e = uses_edges(&m);
    assert_eq!(e.len(), 2);
    let by_to: BTreeMap<&str, _> = e.iter().map(|e| (names(&m)[e.to.as_str()], *e)).collect();
    let (t, o) = (by_to["tgt"], by_to["other"]);
    assert_eq!((t.evidence_total, t.evidence.len()), (3, 3));
    assert_eq!((o.evidence_total, o.evidence.len()), (2, 2));
    // One line each, on the new side, of file 0, in the order of the lines. Two
    // sites on one line are two spans.
    let lines = |e: &review_core::model::graph::Edge| -> Vec<usize> {
        e.evidence
            .iter()
            .map(|s| {
                assert_eq!((s.file, s.side, s.len), (0, SpanSide::New, 1));
                s.start
            })
            .collect()
    };
    assert_eq!(lines(t), [9, 10, 12]);
    assert_eq!(lines(o), [11, 12]);
}

#[test]
fn evidence_is_one_line_per_site_capped_at_32_with_the_exact_total() {
    let text = |v: u8| {
        let calls: String = (0..40).map(|_| "    tgt();\n").collect();
        format!("fn tgt() -> u8 {{\n    {v}\n}}\n\nfn user() {{\n{calls}}}\n")
    };
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    let e = uses_edges(&m);
    assert_eq!(e.len(), 1);
    assert_eq!((e[0].evidence.len(), e[0].evidence_total), (32, 40));
    let starts: Vec<usize> = e[0].evidence.iter().map(|s| s.start).collect();
    assert_eq!(starts, (5..37).collect::<Vec<_>>(), "the first 32 sites");
    // At exactly 32 nothing is cut.
    let text = |v: u8| {
        let calls: String = (0..32).map(|_| "    tgt();\n").collect();
        format!("fn tgt() -> u8 {{\n    {v}\n}}\n\nfn user() {{\n{calls}}}\n")
    };
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    let e = uses_edges(&m);
    assert_eq!((e[0].evidence.len(), e[0].evidence_total), (32, 32));
}

#[test]
fn sites_of_two_classes_are_merged_in_line_order_and_capped_at_32() {
    // 20 calls (class path) and 20 method calls (class member) of one name in
    // one definition, on alternate lines: one edge, `approximate` (the best of its
    // sites), the 32 first lines of the 40, and a total of 40.
    let text = |v: u8| {
        let calls: String = (0..20).map(|_| "    tgt();\n    x.tgt();\n").collect();
        format!("fn tgt() -> u8 {{\n    {v}\n}}\n\nfn user() {{\n{calls}}}\n")
    };
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    let e = uses_edges(&m);
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].provenance, Approximate);
    assert_eq!((e[0].evidence.len(), e[0].evidence_total), (32, 40));
    let starts: Vec<usize> = e[0].evidence.iter().map(|s| s.start).collect();
    assert_eq!(starts, (5..37).collect::<Vec<_>>());
}

#[test]
fn crlf_does_not_move_a_line_or_hide_a_name() {
    let text = |v: u8| {
        format!("fn tgt() -> u8 {{\r\n    {v}\r\n}}\r\n\r\nfn user() {{\r\n    tgt();\r\n}}\r\n")
    };
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    let e = uses_edges(&m);
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].provenance, Approximate);
    assert_eq!(
        e[0].evidence.iter().map(|s| s.start).collect::<Vec<_>>(),
        [5]
    );
}

#[test]
fn a_changed_name_in_a_generated_file_is_no_symbol_and_no_edge() {
    let mut repo = RepoBuilder::new();
    repo.write(
        ".review-tool/config.toml",
        b"version = 1\ngenerated = ['gen/**']\n",
    );
    let text = |v: u8| format!("fn gtgt() -> u8 {{\n    {v}\n}}\n");
    let user = |v: u8| format!("fn user() {{\n    gtgt();\n    // {v}\n}}\n");
    let tgt = |v: u8| format!("fn tgt() -> u8 {{\n    {v}\n}}\n");
    let calls = |v: u8| format!("fn g() {{\n    tgt();\n    // {v}\n}}\n");
    repo.write("gen/a.rs", text(1).as_bytes());
    repo.write("src/user.rs", user(1).as_bytes());
    repo.write("src/tgt.rs", tgt(1).as_bytes());
    repo.write("gen/b.rs", calls(1).as_bytes());
    let base = repo.commit("base");
    repo.write("gen/a.rs", text(2).as_bytes());
    repo.write("src/user.rs", user(2).as_bytes());
    repo.write("src/tgt.rs", tgt(2).as_bytes());
    repo.write("gen/b.rs", calls(2).as_bytes());
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let m = checked(&s);
    // `gtgt` lives in a generated file: no symbol, so nothing to point at.
    // `tgt` is changed, and the generated file that calls it is not read.
    assert_eq!(uses(&m), NONE);
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    // Every file stays listed.
    assert_eq!(m.files.len(), 4);
}

#[test]
fn a_hostile_path_and_a_non_ascii_name_are_escaped_in_the_affected_node() {
    // A non-UTF-8 byte, a control character and a bidi override in the path; a
    // name with a non-ASCII letter (an identifier cannot hold a control one).
    let path: &[u8] = b"d\xff\x1b\xe2\x80\xae/lib.rs";
    let text =
        |v: u8| format!("fn tgt() -> u8 {{\n    {v}\n}}\n\nfn caf\u{e9}() {{\n    tgt();\n}}\n");
    let s = tree_scenario(
        &[(path, TreeEnt::File(text(1).as_bytes()))],
        &[(path, Some(TreeEnt::File(text(2).as_bytes())))],
    );
    let m = checked(&s);
    let n = m
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::AffectedSymbol)
        .expect("an affected node");
    assert_eq!(n.path, escape_text(path));
    assert!(!n.path.contains('\x1b') && !n.path.contains('\u{202e}'));
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(n.path_bytes_hex, hex(path));
    let f = n.symbol.as_ref().expect("fields");
    assert_eq!(f.name, "caf\u{e9}");
    assert_eq!(f.name_bytes_hex, hex("caf\u{e9}".as_bytes()));
    assert_eq!(
        n.id,
        symbol_id(
            Language::Rust,
            SpanSide::New,
            path,
            SymKind::Function,
            "caf\u{e9}".as_bytes(),
            0
        )
    );
}

// ---- the stage is skipped without a changed name; the index cap ----

#[test]
fn n_empty_says_nothing_about_uses() {
    // The hunk is a comment before nothing: no changed symbol, so no name.
    let text = |v: u8| format!("fn a() {{\n    b();\n}}\n\nfn b() {{}}\n\n// {v}\n");
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    assert!(m.nodes.is_empty());
    assert!(m.graph.incomplete.is_empty());
    // Even with the index cut: no name, no `uses_records`.
    let s = two_commits(&[("src/lib.rs", &text(1), &text(2))]);
    let opts = Options {
        max_index_records: 1,
        ..Options::default()
    };
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).expect("model");
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}

#[test]
fn a_cut_index_with_a_changed_name_sets_uses_records() {
    let text = |v: u8| {
        format!("fn tgt() -> u8 {{\n    {v}\n}}\n\nfn user() {{\n    tgt();\n    tgt();\n}}\n")
    };
    let s = two_commits(&[("src/lib.rs", &text(1), &text(2))]);
    let opts = Options {
        max_index_records: 3,
        ..Options::default()
    };
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).expect("model");
    check_conservation(s.repo.path(), &m, &opts).expect("check");
    assert_eq!(m.graph.incomplete, ["uses_records"]);
    // Whole, it is not said.
    let m = checked(&s);
    assert!(m.graph.incomplete.is_empty());
}

// ---- floods ----

const LIMIT: Duration = Duration::from_secs(180);

/// 250,000 uses of one name in one definition of a 1 MiB file: one edge, 32
/// spans, an exact total.
#[test]
fn a_flood_of_uses_of_one_name_in_one_file_is_one_edge() {
    let text = |v: u8| {
        format!(
            "fn f() {{\n    {v};\n}}\n\nfn user() {{\n    {}\n}}\n",
            "f();".repeat(250_000)
        )
    };
    let (old, new) = (text(1), text(2));
    assert!(new.len() < 1024 * 1024);
    let s = two_commits(&[("src/lib.rs", &old, &new)]);
    let (_s, m) = with_timeout(LIMIT, "250,000 uses", move || {
        let m = checked(&s);
        (s, m)
    });
    let e = uses_edges(&m);
    assert_eq!(e.len(), 1);
    assert_eq!((e[0].evidence.len(), e[0].evidence_total), (32, 250_000));
    assert_eq!(e[0].provenance, Approximate);
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}

fn id_of(path: &str, name: &str, ordinal: u32) -> String {
    symbol_id(
        Language::Rust,
        SpanSide::New,
        path.as_bytes(),
        SymKind::Function,
        name.as_bytes(),
        ordinal,
    )
}

/// 5,000 definitions use one changed name: the name keeps 64 edges, those from
/// the 64 smallest ids, and the callers it dropped are no nodes.
#[test]
fn a_flood_of_callers_gives_64_edges_into_a_node_by_smallest_id() {
    let text = |v: u8| {
        let users: String = (0..5_000)
            .map(|i| format!("fn u{i}() {{ f(); }}\n"))
            .collect();
        format!("fn f() {{ {v}; }}\n{users}")
    };
    let s = two_commits(&[("src/lib.rs", &text(1), &text(2))]);
    let m = with_timeout(LIMIT, "5,000 callers", move || {
        let m = checked(&s);
        (s, m)
    })
    .1;
    let e = uses_edges(&m);
    assert_eq!(e.len(), 64);
    assert!(e.iter().all(|e| e.provenance == Approximate));
    let mut want: Vec<String> = (0..5_000)
        .map(|i| id_of("src/lib.rs", &format!("u{i}"), 0))
        .collect();
    want.sort();
    want.truncate(64);
    let mut got: Vec<String> = e.iter().map(|e| e.from.clone()).collect();
    got.sort();
    assert_eq!(got, want);
    assert_eq!(m.graph.incomplete, ["uses_edges_per_node"]);
    // Only the callers that have an edge are nodes.
    let affected = m
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::AffectedSymbol)
        .count();
    assert_eq!(affected, 64);
}

/// One definition uses 100 changed names: 64 edges leave it, to the 64 smallest
/// ids.
#[test]
fn a_definition_that_uses_100_names_keeps_64_edges_by_smallest_id() {
    let text = |v: u8| {
        let fns: String = (0..100)
            .map(|i| format!("fn c{i:03}() {{ {v}; }}\n"))
            .collect();
        let calls: String = (0..100).map(|i| format!("c{i:03}(); ")).collect();
        format!("{fns}\nfn user() {{ {calls}}}\n")
    };
    let s = two_commits(&[("src/lib.rs", &text(1), &text(2))]);
    let m = checked(&s);
    let e = uses_edges(&m);
    assert_eq!(e.len(), 64);
    let mut want: Vec<String> = (0..100)
        .map(|i| id_of("src/lib.rs", &format!("c{i:03}"), 0))
        .collect();
    want.sort();
    want.truncate(64);
    let mut got: Vec<String> = e.iter().map(|e| e.to.clone()).collect();
    got.sort();
    assert_eq!(got, want);
    assert_eq!(m.graph.incomplete, ["uses_edges_per_node"]);
}

/// 20,000 changed functions named `new`, used 100,000 times by 1,000
/// definitions: 16 candidates for each use, 64 edges into each, and the codes
/// say so.
#[test]
fn twenty_thousand_symbols_named_new_are_capped_at_16_candidates_and_64_edges() {
    let a = |v: u8| {
        (0..20_000)
            .map(|_| format!("fn new() {{ {v}; }}\n"))
            .collect::<String>()
    };
    let b = |v: u8| {
        let users: String = (0..1_000)
            .map(|i| format!("fn u{i}() {{ {} }}\n", "new(); ".repeat(100)))
            .collect();
        format!("{users}// {v}\n")
    };
    let s = two_commits(&[("a.rs", &a(1), &a(2)), ("b.rs", &b(1), &b(2))]);
    let m = with_timeout(LIMIT, "20,000 names", move || {
        let m = checked(&s);
        (s, m)
    })
    .1;
    assert_eq!(
        m.graph.incomplete,
        ["uses_candidates", "uses_edges_per_node"]
    );
    let e = uses_edges(&m);
    assert_eq!(e.len(), 16 * 64);
    // The 16 smallest ids of the 20,000, and for each the 64 smallest callers.
    let mut targets: Vec<String> = (0..20_000).map(|k| id_of("a.rs", "new", k)).collect();
    targets.sort();
    targets.truncate(16);
    let mut callers: Vec<String> = (0..1_000)
        .map(|i| id_of("b.rs", &format!("u{i}"), 0))
        .collect();
    callers.sort();
    callers.truncate(64);
    let mut into: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in &e {
        into.entry(e.to.as_str()).or_default().push(e.from.as_str());
        assert_eq!(e.provenance, Inferred);
        assert_eq!((e.evidence.len(), e.evidence_total), (32, 100));
    }
    assert_eq!(
        into.keys().copied().collect::<Vec<_>>(),
        targets.iter().map(String::as_str).collect::<Vec<_>>()
    );
    for (to, mut from) in into {
        from.sort_unstable();
        assert_eq!(
            from,
            callers.iter().map(String::as_str).collect::<Vec<_>>(),
            "{to}"
        );
    }
    // Out of each caller: at most 16.
    let mut out: BTreeMap<&str, usize> = BTreeMap::new();
    for e in uses_edges(&m) {
        *out.entry(e.from.as_str()).or_default() += 1;
    }
    assert!(out.values().all(|&n| n == 16));
}

/// 1,600 changed names each used by 64 definitions, 50 names for each: 102,400
/// edges want to exist, and the cap of 100,000 for `defines` and `uses` together
/// stops the stage.
#[test]
fn the_total_edge_cap_sets_uses_edges() {
    let a = |v: u8| {
        (0..1_600)
            .map(|i| format!("fn c{i:04}() {{ {v}; }}\n"))
            .collect::<String>()
    };
    let b = |v: u8| {
        let users: String = (0..2_048)
            .map(|j| {
                let calls: String = (0..50)
                    .map(|t| format!("c{:04}(); ", (50 * j + t) % 1_600))
                    .collect();
                format!("fn u{j:04}() {{ {calls}}}\n")
            })
            .collect();
        format!("{users}// {v}\n")
    };
    let (old, new) = (b(1), b(2));
    assert!(new.len() < 1024 * 1024, "{}", new.len());
    let s = two_commits(&[("a.rs", &a(1), &a(2)), ("b.rs", &old, &new)]);
    let m = with_timeout(Duration::from_secs(600), "the total cap", move || {
        let m = checked(&s);
        (s, m)
    })
    .1;
    assert!(
        m.graph.incomplete.contains(&"uses_edges".to_owned()),
        "{:?}",
        m.graph.incomplete
    );
    let defines = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Defines)
        .count();
    assert_eq!(defines, 1_600);
    assert_eq!(uses_edges(&m).len() + defines, 100_000);
}

/// 5,000 paths hold one pair of blobs: every path has its own nodes and edges,
/// and the caps count them all.
#[test]
fn many_paths_with_one_pair_cannot_pass_the_caps() {
    let body = |v: u8| format!("fn tgt() {{ {v}; }}\nfn user() {{ tgt(); }}\n");
    let (old, new) = (body(1), body(2));
    let paths: Vec<String> = (0..5_000).map(|i| format!("d{i:04}/lib.rs")).collect();
    let base: Vec<(&[u8], TreeEnt)> = paths
        .iter()
        .map(|p| (p.as_bytes(), TreeEnt::File(old.as_bytes())))
        .collect();
    let head: Vec<(&[u8], Option<TreeEnt>)> = paths
        .iter()
        .map(|p| (p.as_bytes(), Some(TreeEnt::File(new.as_bytes()))))
        .collect();
    let s = tree_scenario(&base, &head);
    let m = with_timeout(LIMIT, "5,000 paths", move || {
        let m = checked(&s);
        (s, m)
    })
    .1;
    // 5,000 targets named `tgt`: 16 candidates for each use and 64 edges into
    // each of those 16.
    let e = uses_edges(&m);
    assert_eq!(e.len(), 16 * 64);
    assert_eq!(
        m.graph.incomplete,
        ["uses_candidates", "uses_edges_per_node"]
    );
    let total = m.edges.len();
    assert!(total <= 100_000);
    // Each edge runs between nodes of two paths, by id.
    let mut per_from: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &e {
        *per_from.entry(e.from.as_str()).or_default() += 1;
    }
    assert!(per_from.values().all(|&n| n <= 16));
}

// ---- the quadratic trap ----

/// 30,000 nested modules and then 30,000 constants that use one name: linear.
#[test]
fn deep_rust_nesting_followed_by_many_uses_is_linear() {
    let text = |v: u8| {
        let open = "mod a {".repeat(30_000);
        let close = "}".repeat(30_000);
        let uses = "const C: u8 = f();\n".repeat(30_000);
        format!("fn f() -> u8 {{ {v} }}\n{open}{close}\n{uses}")
    };
    let (old, new) = (text(1), text(2));
    assert!(new.len() < 1024 * 1024);
    let s = two_commits(&[("src/lib.rs", &old, &new)]);
    let m = with_timeout(LIMIT, "30,000 nested modules", move || {
        let m = checked(&s);
        (s, m)
    })
    .1;
    // `f` keeps 64 edges. Only the first 20,000 constants are admitted as
    // affected nodes, and the 64 are the smallest ids among them.
    assert_eq!(uses_edges(&m).len(), 64);
    assert_eq!(m.graph.incomplete, ["symbols_nodes", "uses_edges_per_node"]);
}

/// 500 nested classes and then 200,000 calls at the top level, and one in a
/// function: linear.
#[test]
fn deep_python_nesting_followed_by_many_uses_is_linear() {
    let text = |v: u8| {
        let mut s = format!("def f():\n    return {v}\n");
        for k in 0..500 {
            s.push_str(&" ".repeat(k));
            s.push_str("class A:\n");
        }
        s.push_str(&" ".repeat(500));
        s.push_str("pass\n");
        s.push_str(&"f()\n".repeat(200_000));
        s.push_str("def user():\n    f()\n");
        s
    };
    let (old, new) = (text(1), text(2));
    assert!(new.len() < 1024 * 1024, "{}", new.len());
    let s = two_commits(&[("m.py", &old, &new)]);
    let m = with_timeout(LIMIT, "500 nested classes", move || {
        let m = checked(&s);
        (s, m)
    })
    .1;
    // The calls at the top level have no definition around them.
    assert_eq!(uses(&m), edge("user", "f", Approximate));
}

/// `f(f(f(...)))` 20,000 deep: 20,000 sites in one definition, one edge.
#[test]
fn a_deep_call_chain_is_one_edge_with_an_exact_total() {
    let text = |v: u8| {
        format!(
            "fn f(x: u8) -> u8 {{ {v}; x }}\nfn user() {{ {}0{} }}\n",
            "f(".repeat(20_000),
            ")".repeat(20_000)
        )
    };
    let s = two_commits(&[("src/lib.rs", &text(1), &text(2))]);
    let m = with_timeout(LIMIT, "20,000 deep", move || {
        let m = checked(&s);
        (s, m)
    })
    .1;
    let e = uses_edges(&m);
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].evidence_total, 20_000);
}

// ---- sets of nodes ----

#[test]
fn every_model_with_uses_lists_each_edge_node_once_and_in_order() {
    let text = |v: u8| {
        format!(
            "fn tgt() -> u8 {{\n    {v}\n}}\n\nfn a() {{\n    tgt();\n}}\n\nfn b() {{\n    tgt();\n}}\n"
        )
    };
    let m = checked(&two_commits(&[("src/lib.rs", &text(1), &text(2))]));
    let ids: BTreeSet<&str> = m.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids.len(), m.nodes.len());
    for e in uses_edges(&m) {
        assert!(ids.contains(e.from.as_str()) && ids.contains(e.to.as_str()));
    }
    let kinds: Vec<_> = m.nodes.iter().map(|n| n.kind).collect();
    let mut sorted = kinds.clone();
    sorted.sort();
    assert_eq!(kinds, sorted, "changed symbols, then affected ones");
}
