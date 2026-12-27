//! Changed symbols in the public model: nodes, ids and `defines` edges (M1.5b
//! Task 31, R77). Fixtures are synthetic.

use review_core::model::Model;
use review_core::model::graph::{
    DocState, EdgeKind, NodeKind, Provenance, SpanSide, SymKind, symbol_id,
};
use review_core::{Options, build_model, check_conservation};
use review_testkit::{RepoBuilder, Scenario, TreeEnt, tree_scenario};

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

const RS_OLD: &str = "fn alpha() {\n    one();\n}\n\nfn beta() {\n    two();\n}\n";
const RS_NEW: &str = "fn alpha() {\n    uno();\n}\n\nfn beta() {\n    two();\n}\n";

/// `(path, name, state, side)` of the symbol nodes, sorted: the order of the
/// nodes is by id, which says nothing about the files.
fn symbols(m: &Model) -> Vec<(String, String, DocState, SpanSide)> {
    let mut v: Vec<_> = m
        .nodes
        .iter()
        .filter_map(|n| {
            n.symbol
                .as_ref()
                .map(|s| (n.path.clone(), s.name.clone(), n.state, s.side))
        })
        .collect();
    v.sort();
    v
}

fn sym(
    path: &str,
    name: &str,
    state: DocState,
    side: SpanSide,
) -> (String, String, DocState, SpanSide) {
    (path.to_owned(), name.to_owned(), state, side)
}

#[test]
fn a_changed_function_has_a_node_and_a_defines_edge() {
    let s = two_commits(&[("src/lib.rs", RS_OLD, RS_NEW)]);
    let m = checked(&s);
    assert_eq!(m.nodes.len(), 1, "{:?}", m.nodes);
    let n = &m.nodes[0];
    assert_eq!(n.kind, NodeKind::ChangedSymbol);
    assert_eq!(n.state, DocState::Modified);
    assert_eq!(
        n.id,
        symbol_id(
            review_core::model::graph::Language::Rust,
            SpanSide::New,
            b"src/lib.rs",
            SymKind::Function,
            b"alpha",
            0
        )
    );
    assert_eq!(m.edges.len(), 1);
    let e = &m.edges[0];
    assert_eq!(e.kind, EdgeKind::Defines);
    assert_eq!(
        (e.from.as_str(), e.to.as_str()),
        (m.hunks[0].id.as_str(), n.id.as_str())
    );
    assert_eq!(e.provenance, Provenance::Deterministic);
    assert_eq!((e.evidence.len(), e.evidence_total), (1, 1));
    assert_eq!(
        (
            e.evidence[0].file,
            e.evidence[0].side,
            e.evidence[0].start,
            e.evidence[0].len
        ),
        (0, SpanSide::New, 1, 1)
    );
    assert!(m.graph.incomplete.is_empty());
    // The JSON has the R77 fields in order.
    let json = serde_json::to_string(n).expect("json");
    assert!(
        json.contains(r#""state":"modified","name":"alpha","name_bytes_hex":"616c706861","symbol_kind":"function","lang":"rust","side":"new","start":0,"len":3}"#),
        "{json}"
    );
}

#[test]
fn a_hunk_in_a_python_file_and_in_a_rust_file_each_yield_a_node_and_an_edge() {
    let py_old = "def f():\n    return 1\n\nclass K:\n    def m(self):\n        return 1\n";
    let py_new = py_old.replace("return 1\n\nclass", "return 2\n\nclass");
    let s = two_commits(&[("a.rs", RS_OLD, RS_NEW), ("b.py", py_old, &py_new)]);
    let m = checked(&s);
    assert_eq!(
        symbols(&m),
        [
            sym("a.rs", "alpha", DocState::Modified, SpanSide::New),
            sym("b.py", "f", DocState::Modified, SpanSide::New),
        ]
    );
    assert_eq!(m.edges.len(), 2);
    for e in &m.edges {
        assert_eq!(e.kind, EdgeKind::Defines);
        assert_eq!(e.provenance, Provenance::Deterministic);
        assert!(m.nodes.iter().any(|n| n.id == e.to));
        assert!(m.hunks.iter().any(|h| h.id == e.from));
    }
    let py = m
        .nodes
        .iter()
        .find(|n| n.path == "b.py")
        .expect("python node");
    assert_eq!(
        py.symbol.as_ref().expect("symbol").lang,
        review_core::model::graph::Language::Python
    );
}

#[test]
fn a_comment_hunk_before_a_function_defines_it_approximately() {
    let old = "fn a() {}\n\n// about b\nfn b() {}\n";
    let new = old.replace("// about b", "// about b, longer");
    let s = two_commits(&[("src/lib.rs", old, &new)]);
    let m = checked(&s);
    assert_eq!(
        symbols(&m),
        [sym("src/lib.rs", "b", DocState::Modified, SpanSide::New)]
    );
    assert_eq!(m.edges.len(), 1);
    assert_eq!(m.edges[0].provenance, Provenance::Approximate);
}

#[test]
fn a_removed_function_is_a_node_on_the_old_side() {
    let old = "fn keep() {}\nfn gone() {\n    1;\n}\n";
    let s = two_commits(&[("src/lib.rs", old, "fn keep() {}\n")]);
    let m = checked(&s);
    assert_eq!(
        symbols(&m),
        [sym("src/lib.rs", "gone", DocState::Removed, SpanSide::Old)]
    );
    let e = &m.edges[0];
    assert_eq!(
        (e.kind, e.evidence[0].side),
        (EdgeKind::Defines, SpanSide::Old)
    );
    let s = m.nodes[0].symbol.as_ref().expect("symbol");
    assert_eq!((s.start, s.len), (1, 3));
}

#[test]
fn a_deleted_file_lists_its_functions_on_the_old_side() {
    let mut repo = RepoBuilder::new();
    repo.write("src/lib.rs", b"fn keep() {}\n");
    repo.write("src/gone.rs", RS_OLD.as_bytes());
    let base = repo.commit("base");
    repo.remove("src/gone.rs");
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let m = checked(&s);
    assert_eq!(
        symbols(&m),
        [
            sym("src/gone.rs", "alpha", DocState::Removed, SpanSide::Old),
            sym("src/gone.rs", "beta", DocState::Removed, SpanSide::Old),
        ]
    );
    assert!(m.graph.incomplete.is_empty());
}

#[test]
fn a_go_file_has_no_symbols_and_no_incomplete_code() {
    let old = "package main\n\nfunc g() {\n\tone()\n}\n";
    let s = two_commits(&[("main.go", old, &old.replace("one", "uno"))]);
    let m = checked(&s);
    assert!(m.nodes.is_empty(), "{:?}", m.nodes);
    assert!(m.edges.is_empty());
    // The file stays listed with its hunk, and says it has no grammar.
    assert_eq!(m.hunks.len(), 1);
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}

#[test]
fn a_file_whose_new_side_did_not_parse_has_no_removed_symbols() {
    // The new side has a syntax error: whether a name is gone is unknown.
    let new = "fn alpha( {\n    uno();\n}\n";
    let s = two_commits(&[("src/lib.rs", RS_OLD, new)]);
    let m = checked(&s);
    assert!(m.nodes.is_empty(), "{:?}", m.nodes);
    assert!(!m.hunks.is_empty(), "the file stays listed");
    assert!(m.not_analyzed.iter().any(|n| n.path == "src/lib.rs"));
}

#[test]
fn a_file_whose_old_side_did_not_parse_still_gives_its_new_side_changed_symbols() {
    // The old side is broken: whether `alpha` is new is unknown, so it is
    // modified and not added.
    let old = "fn alpha( {\n    one();\n}\n";
    let s = two_commits(&[("src/lib.rs", old, RS_NEW)]);
    let m = checked(&s);
    assert!(m.not_analyzed.iter().any(|n| n.path == "src/lib.rs"));
    assert!(
        m.nodes.iter().all(|n| n.state == DocState::Modified),
        "{:?}",
        m.nodes
    );
}

/// `n` functions in one file, all edited by one hunk.
fn many_functions(n: usize) -> Scenario {
    let text = |v: u8| {
        let mut s = String::new();
        for i in 0..n {
            s.push_str(&format!("fn f{i}() {{ {v}; }}\n"));
        }
        s
    };
    two_commits(&[("src/lib.rs", &text(1), &text(2))])
}

#[test]
fn the_node_cap_sets_symbols_nodes() {
    // The cap is 20,000: one function over it.
    let s = many_functions(20_001);
    let m = checked(&s);
    let nodes = m
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::ChangedSymbol)
        .count();
    assert_eq!(nodes, 20_000);
    assert_eq!(m.graph.incomplete, ["symbols_nodes"]);
    // One hunk, and an edge for each node that was kept.
    assert_eq!(m.hunks.len(), 1);
    assert_eq!(m.edges.len(), 20_000);
    // File order, then definition order: the one that was dropped is the last.
    assert!(
        !m.nodes
            .iter()
            .any(|n| n.symbol.as_ref().is_some_and(|s| s.name == "f20000"))
    );
    assert!(
        m.nodes
            .iter()
            .any(|n| n.symbol.as_ref().is_some_and(|s| s.name == "f19999"))
    );
    // At the cap exactly, nothing is said.
    let m = checked(&many_functions(20_000));
    assert_eq!(m.nodes.len(), 20_000);
    assert!(m.graph.incomplete.is_empty());
}

#[test]
fn the_same_blob_pair_at_many_paths_gives_a_node_for_each_path_and_the_cap_counts_them() {
    // 5,000 paths hold one pair of blobs of 5 functions each: 25,000 nodes
    // would be the answer, and the cap keeps 20,000.
    let body = |v: u8| {
        (0..5)
            .map(|i| format!("fn f{i}() {{ {v}; }}\n"))
            .collect::<String>()
    };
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
    let m = checked(&s);
    assert_eq!(m.nodes.len(), 20_000);
    assert_eq!(m.graph.incomplete, ["symbols_nodes"]);
    // Five nodes for each of the first 4,000 paths, and none for the rest: the
    // cap falls in file order.
    let mut per_path = std::collections::BTreeMap::new();
    for n in &m.nodes {
        *per_path.entry(n.path.clone()).or_insert(0usize) += 1;
    }
    assert_eq!(per_path.len(), 4_000);
    assert!(per_path.values().all(|&c| c == 5));
    assert!(per_path.contains_key("d0000/lib.rs") && per_path.contains_key("d3999/lib.rs"));
    assert!(!per_path.contains_key("d4000/lib.rs"));
}

#[test]
fn two_paths_with_an_identical_blob_pair_give_two_nodes_and_two_sets_of_edges() {
    let s = two_commits(&[("a/lib.rs", RS_OLD, RS_NEW), ("b/lib.rs", RS_OLD, RS_NEW)]);
    let m = checked(&s);
    assert_eq!(
        symbols(&m),
        [
            sym("a/lib.rs", "alpha", DocState::Modified, SpanSide::New),
            sym("b/lib.rs", "alpha", DocState::Modified, SpanSide::New),
        ]
    );
    assert_eq!(m.edges.len(), 2);
    assert_ne!(m.edges[0].from, m.edges[1].from);
    assert_ne!(m.edges[0].to, m.edges[1].to);
}

#[test]
fn a_hostile_path_is_escaped_with_its_exact_bytes() {
    // Non-UTF-8, a control character and a bidi override in the path.
    let path: &[u8] = b"d\xff\x1b\xe2\x80\xae/lib.rs";
    let s = tree_scenario(
        &[(path, TreeEnt::File(RS_OLD.as_bytes()))],
        &[(path, Some(TreeEnt::File(RS_NEW.as_bytes())))],
    );
    let m = checked(&s);
    assert_eq!(m.nodes.len(), 1);
    let n = &m.nodes[0];
    assert_eq!(n.path, review_core::escape_text(path));
    assert!(
        !n.path.contains('\x1b') && !n.path.contains('\u{202e}'),
        "{:?}",
        n.path
    );
    let hex: String = path.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(n.path_bytes_hex, hex);
    assert_eq!(
        n.id,
        symbol_id(
            review_core::model::graph::Language::Rust,
            SpanSide::New,
            path,
            SymKind::Function,
            b"alpha",
            0
        )
    );
}

#[test]
fn a_non_ascii_name_keeps_its_exact_bytes_and_nfc_and_nfd_are_two_symbols() {
    // `\u{e9}` (NFC) and `e\u{301}` (NFD) are two names (R78): exact bytes.
    let old = "def caf\u{e9}():\n    return 1\n\ndef cafe\u{301}():\n    return 1\n";
    let new = old.replace("return 1", "return 2");
    let s = two_commits(&[("m.py", old, &new)]);
    let m = checked(&s);
    assert_eq!(m.nodes.len(), 2, "{:?}", m.nodes);
    let mut hexes: Vec<String> = m
        .nodes
        .iter()
        .map(|n| n.symbol.as_ref().expect("symbol").name_bytes_hex.clone())
        .collect();
    hexes.sort();
    assert_eq!(hexes, ["63616665cc81", "636166c3a9"]);
}

#[test]
fn a_name_of_256_bytes_is_a_symbol_and_one_of_257_is_skipped_and_flagged() {
    let text = |len: usize, v: u8| format!("fn {}() {{\n    {v};\n}}\n", "n".repeat(len));
    let s = two_commits(&[("src/lib.rs", &text(256, 1), &text(256, 2))]);
    let m = checked(&s);
    assert_eq!(m.nodes.len(), 1);
    assert_eq!(m.nodes[0].symbol.as_ref().expect("symbol").name.len(), 256);
    assert!(m.graph.incomplete.is_empty());
    let s = two_commits(&[("src/lib.rs", &text(257, 1), &text(257, 2))]);
    let m = checked(&s);
    assert!(m.nodes.is_empty());
    assert_eq!(m.graph.incomplete, ["symbols_names"]);
    assert_eq!(m.hunks.len(), 1, "the file stays listed");
}

#[test]
fn a_model_with_symbols_and_docs_passes_check_conservation() {
    // A doc node and symbol nodes together: each sorted by (kind, id).
    let mut repo = RepoBuilder::new();
    repo.write("AGENTS.md", b"Rules.\n");
    repo.write("src/lib.rs", RS_OLD.as_bytes());
    repo.write("src/m.py", b"def f():\n    return 1\n");
    let base = repo.commit("base");
    repo.write("src/lib.rs", RS_NEW.as_bytes());
    repo.write("src/m.py", b"def f():\n    return 2\n");
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let m = checked(&s);
    let kinds: Vec<NodeKind> = m.nodes.iter().map(|n| n.kind).collect();
    assert_eq!(
        kinds,
        [
            NodeKind::Doc,
            NodeKind::ChangedSymbol,
            NodeKind::ChangedSymbol
        ]
    );
    // The doc node keeps its R68 shape in the JSON.
    let json = serde_json::to_string(&m.nodes[0]).expect("json");
    assert!(json.ends_with(r#""state":"unchanged"}"#), "{json}");
}

// ---- the M1.5b fixtures (Task 35) ----

/// `(path, name, state)` of each symbol node of a model, sorted.
fn symbol_nodes(m: &Model) -> Vec<(String, String, DocState)> {
    let mut v: Vec<_> = m
        .nodes
        .iter()
        .filter_map(|n| {
            n.symbol
                .as_ref()
                .map(|s| (n.path.clone(), s.name.clone(), n.state))
        })
        .collect();
    v.sort();
    v
}

/// Each new fixture is in both registries, so the loops that open every
/// scenario, run `check` and compare with the I1 oracle cover it.
#[test]
fn the_m1_5b_fixtures_are_in_the_registries() {
    for name in ["symbols", "uses"] {
        assert!(
            review_testkit::openable_scenarios()
                .iter()
                .any(|(n, _)| *n == name),
            "{name} is not openable"
        );
        assert!(
            review_testkit::git_safe_scenarios()
                .iter()
                .any(|(n, _)| *n == name),
            "{name} is not git safe"
        );
    }
}

/// The model of each fixture passes `check`, with the files, symbols and edges
/// that the fixture says it has.
#[test]
fn the_m1_5b_fixtures_model_and_pass_check() {
    for (name, s, files) in [
        ("symbols", review_testkit::symbols(), 2),
        ("uses", review_testkit::uses(), 1),
    ] {
        let m = checked(&s);
        assert_eq!(m.files.len(), files, "{name}");
        assert_eq!(m.config.error, None, "{name}");
        assert!(
            m.nodes.iter().any(|n| n.symbol.is_some()),
            "{name}: no symbol node"
        );
        assert!(
            m.edges.iter().any(|e| e.kind == EdgeKind::Uses),
            "{name}: no uses edge"
        );
    }
}

/// `(from, to, provenance, evidence spans, evidence_total)` of each `uses`
/// edge, by the names of its two ends, sorted.
fn use_edges(m: &Model) -> Vec<(String, String, Provenance, usize, usize)> {
    let name = |id: &str| {
        let n = m.nodes.iter().find(|n| n.id == id).expect("endpoint node");
        format!("{}:{}", n.path, n.symbol.as_ref().expect("symbol").name)
    };
    let mut v: Vec<_> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Uses)
        .map(|e| {
            (
                name(&e.from),
                name(&e.to),
                e.provenance,
                e.evidence.len(),
                e.evidence_total,
            )
        })
        .collect();
    v.sort();
    v
}

/// What `symbols` is built to show, case by case (its doc comment).
#[test]
fn the_symbols_fixture_has_the_nodes_and_edges_its_cases_name() {
    use DocState::{Added, Modified, Removed, Unchanged};
    let m = checked(&review_testkit::symbols());
    let node = |p: &str, n: &str, st| (p.to_owned(), n.to_owned(), st);
    assert_eq!(
        symbol_nodes(&m),
        [
            node("src/lib.rs", "grand_total", Added),
            node("src/lib.rs", "old_total", Removed),
            node("src/lib.rs", "plain", Modified),
            node("src/lib.rs", "report", Modified),
            node("src/lib.rs", "retire", Removed),
            node("src/lib.rs", "scale", Modified),
            node("src/lib.rs", "stale", Unchanged),
            node("src/shelf.rs", "audit", Unchanged),
            node("src/shelf.rs", "bump", Modified),
            node("src/shelf.rs", "shadow", Unchanged),
        ]
    );
    // The attribute alone ties `plain` by decoration. The other hunks overlap.
    let defines: Vec<_> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Defines)
        .map(|e| e.provenance)
        .collect();
    assert_eq!(defines.len(), 7);
    assert_eq!(
        defines
            .iter()
            .filter(|p| **p == Provenance::Approximate)
            .count(),
        1
    );
    assert!(!defines.contains(&Provenance::Inferred));
    let edge = |from: &str, to: &str, p| (from.to_owned(), to.to_owned(), p, 1, 1);
    assert_eq!(
        use_edges(&m),
        [
            // A plain call, a call to the new name, and a stale call to the old one.
            edge(
                "src/lib.rs:report",
                "src/lib.rs:grand_total",
                Provenance::Approximate
            ),
            edge(
                "src/lib.rs:report",
                "src/lib.rs:scale",
                Provenance::Approximate
            ),
            edge(
                "src/lib.rs:stale",
                "src/lib.rs:old_total",
                Provenance::Inferred
            ),
            // A method call, and a read of a local that is named like `scale`.
            edge(
                "src/shelf.rs:audit",
                "src/shelf.rs:bump",
                Provenance::Inferred
            ),
            edge(
                "src/shelf.rs:shadow",
                "src/lib.rs:scale",
                Provenance::Inferred
            ),
        ]
    );
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}

/// What `uses` is built to show: a caller in an unchanged file, a second
/// definition, a symlink that is never read and a sibling that does not parse.
#[test]
fn the_uses_fixture_has_the_edge_from_an_unchanged_caller() {
    let m = checked(&review_testkit::uses());
    assert_eq!(
        symbol_nodes(&m),
        [
            (
                "pantry/rates.py".to_owned(),
                "convert".to_owned(),
                DocState::Modified
            ),
            (
                "pantry/report.py".to_owned(),
                "summary".to_owned(),
                DocState::Unchanged
            ),
        ]
    );
    // `legacy.py` defines a second `convert`, so the edge is inferred, and the
    // unchanged caller has no span: the total is 1 and the list is empty.
    assert_eq!(
        use_edges(&m),
        [(
            "pantry/report.py:summary".to_owned(),
            "pantry/rates.py:convert".to_owned(),
            Provenance::Inferred,
            0,
            1
        )]
    );
    // `broken.py` mentions `convert` and does not parse. `linked.py` is a
    // symlink: no node, no path, no code.
    assert_eq!(m.graph.incomplete, ["uses_unparsed"]);
    assert!(m.nodes.iter().all(|n| !n.path.contains("linked")));
}
