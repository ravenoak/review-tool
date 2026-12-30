//! The change graph in the public model (M1.5a, ADR 0024, R68 to R74).

use review_core::{Options, build_model};
use review_testkit::{RepoBuilder, Scenario};

/// One file, edited in place: no move, no group, no doc. It is a Go file: a
/// Rust or Python file has symbols, and so nodes and `defines` edges (M1.5b).
fn simple() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("src/lib.go", b"func one() {}\n");
    let base = repo.commit("base");
    repo.write("src/lib.go", b"func one() {}\nfunc two() {}\n");
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

#[test]
fn every_model_has_an_empty_graph_when_nothing_relates() {
    let s = simple();
    let json = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"))
        .to_json();
    // The three keys come after `hunks` and before `not_analyzed`, always.
    let hunks = json.find("\n  \"hunks\": [").expect("hunks key");
    let nodes = json.find("\n  \"nodes\": [],").expect("nodes key, empty");
    let edges = json.find("\n  \"edges\": [],").expect("edges key, empty");
    let graph = json
        .find("\n  \"graph\": {\n    \"incomplete\": []\n  },")
        .expect("graph key, empty");
    let not_analyzed = json.find("\n  \"not_analyzed\"").expect("not_analyzed key");
    assert!(hunks < nodes && nodes < edges && edges < graph && graph < not_analyzed);
}

// ---- group edges (M1.5a Task 24, R70) ----

use review_core::check_conservation;
use review_core::model::Model;
use review_core::model::graph::{EdgeKind, Provenance, SpanSide};

/// The edges M1.5a makes. The Rust and Python files of the fixtures also give
/// `defines` edges and symbol nodes (M1.5b, `tests/symbols.rs`), which these
/// tests leave out: they are about the other kinds.
fn relation_edges(m: &Model) -> Vec<&review_core::model::graph::Edge> {
    m.edges
        .iter()
        .filter(|e| e.kind != EdgeKind::Defines)
        .collect()
}

/// The doc nodes of the model.
fn doc_nodes(m: &Model) -> Vec<&review_core::model::graph::Node> {
    m.nodes
        .iter()
        .filter(|n| n.kind == review_core::model::graph::NodeKind::Doc)
        .collect()
}

fn model_of(s: &Scenario) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

/// The id of the one hunk of the file at `path`.
fn hunk_id(m: &Model, path: &str) -> String {
    let file = m
        .files
        .iter()
        .position(|f| f.new_path.as_deref() == Some(path))
        .unwrap_or_else(|| panic!("no file {path:?}"));
    let found: Vec<_> = m.hunks.iter().filter(|h| h.file == file).collect();
    assert_eq!(found.len(), 1, "{path}");
    found[0].id.clone()
}

/// The ids of the twelve group members, `calls/c00.rs` to `calls/c11.rs`.
fn member_ids(m: &Model) -> Vec<String> {
    (0..12)
        .map(|n| hunk_id(m, &format!("calls/c{n:02}.rs")))
        .collect()
}

#[test]
fn the_deviant_c13_deviates_from_the_representative() {
    let s = review_testkit::mechanical_group_with_deviant();
    let m = model_of(&s);
    let ids = member_ids(&m);
    let rep = ids.iter().min().expect("members").clone();
    let c13 = hunk_id(&m, "calls/c13.rs");
    let from_c13: Vec<_> = relation_edges(&m)
        .into_iter()
        .filter(|e| e.from == c13)
        .collect();
    assert_eq!(from_c13.len(), 1, "{from_c13:?}");
    let e = from_c13[0];
    assert_eq!(e.kind, EdgeKind::DeviatesFrom);
    assert_eq!(e.to, rep);
    assert_eq!(e.provenance, Provenance::Deterministic);
    assert_eq!(e.evidence_total, 2);
    assert_eq!(e.evidence.len(), 2);
    assert!(e.evidence.iter().all(|s| s.side == SpanSide::New));
    assert_eq!(e.scope, None);
    // Eleven members point at the representative, which has no edge of its own.
    let same: Vec<_> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::SameEditAs)
        .collect();
    assert_eq!(same.len(), 11);
    assert!(same.iter().all(|e| e.to == rep && e.from != rep));
    assert!(
        same.iter()
            .all(|e| e.provenance == Provenance::Deterministic)
    );
    assert_eq!(
        relation_edges(&m).len(),
        12,
        "no other relation edge exists"
    );
    assert!(doc_nodes(&m).is_empty());
    assert!(m.graph.incomplete.is_empty());
    check_conservation(s.repo.path(), &m, &Options::default())
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
}

#[test]
fn c12_the_superset_has_no_edge() {
    // Issue #82: `calls/c12.rs` has the removed line of the group plus a second
    // edit in the same hunk. It is not a member and not a deviant, so it has no
    // edge, in either direction. The same holds for the unrelated edit.
    let s = review_testkit::mechanical_group_with_deviant();
    let m = model_of(&s);
    // The model has the group, so the test is not vacuous.
    assert_eq!(relation_edges(&m).len(), 12);
    for path in ["calls/c12.rs", "calls/other.rs"] {
        let id = hunk_id(&m, path);
        assert!(
            relation_edges(&m)
                .iter()
                .all(|e| e.from != id && e.to != id),
            "{path} has an edge"
        );
    }
}

#[test]
fn the_group_edges_carry_the_new_side_spans_of_both_hunks() {
    let s = review_testkit::mechanical_group_with_deviant();
    let m = model_of(&s);
    assert_eq!(relation_edges(&m).len(), 12);
    let rep = member_ids(&m).into_iter().min().expect("members");
    let rep_hunk = m.hunks.iter().find(|h| h.id == rep).expect("rep hunk");
    let want = |h: &review_core::model::ModelHunk| review_core::model::graph::Span {
        file: h.file,
        side: SpanSide::New,
        start: h.new_start,
        len: h.new_len,
    };
    for e in relation_edges(&m) {
        let from = m.hunks.iter().find(|h| h.id == e.from).expect("from hunk");
        assert_eq!(e.evidence, [want(from), want(rep_hunk)]);
    }
}

// ---- item-level moved-from (M1.5a Task 25, R71) ----

use review_core::model::graph::Span;
use review_core::model::{ModelFile, ModelHunk};
use review_core::{ChangeKind, Tier};

/// A Rust function of four lines, named for its case.
fn rs_fn(name: &str, delta: u32) -> String {
    format!(
        "fn {name}(count: u32) -> u32 {{\n    let shifted = count + {delta};\n    shifted\n}}\n"
    )
}

/// Items are separated by one blank line, the way a formatter writes them.
fn join(items: &[&str]) -> String {
    items.join("\n")
}

/// A scenario from two lists of files. A head entry of `None` removes the file.
fn two_commits(base: &[(&str, &str)], head: &[(&str, Option<&str>)]) -> Scenario {
    let mut repo = RepoBuilder::new();
    for (path, text) in base {
        repo.write(path, text.as_bytes());
    }
    let base = repo.commit("base");
    for (path, text) in head {
        match text {
            Some(text) => repo.write(path, text.as_bytes()),
            None => repo.remove(path),
        }
    }
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

fn file_of(f: &ModelFile) -> Option<&str> {
    f.new_path.as_deref().or(f.old_path.as_deref())
}

fn file_index(m: &Model, path: &str) -> usize {
    m.files
        .iter()
        .position(|f| file_of(f) == Some(path))
        .unwrap_or_else(|| panic!("no file {path:?}"))
}

fn hunks_of<'a>(m: &'a Model, path: &str) -> Vec<&'a ModelHunk> {
    let index = file_index(m, path);
    m.hunks.iter().filter(|h| h.file == index).collect()
}

/// The `moved_from` edges as `(from path, to path, evidence_total)`, in the order
/// of the model. Each endpoint is the one hunk of its file that has lines.
fn move_edges(m: &Model) -> Vec<(String, String, usize)> {
    let path_of = |id: &str| {
        let h = m
            .hunks
            .iter()
            .find(|h| h.id == id)
            .unwrap_or_else(|| panic!("no hunk {id}"));
        file_of(&m.files[h.file]).expect("path").to_owned()
    };
    m.edges
        .iter()
        .filter(|e| e.kind == EdgeKind::MovedFrom)
        .map(|e| (path_of(&e.from), path_of(&e.to), e.evidence_total))
        .collect()
}

fn span(file: usize, side: SpanSide, start: usize, len: usize) -> Span {
    Span {
        file,
        side,
        start,
        len,
    }
}

fn check(s: &Scenario, m: &Model) {
    check_conservation(s.repo.path(), m, &Options::default())
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
}

#[test]
fn a_file_split_gives_moved_from_edges_between_the_hunks() {
    // `big.rs` keeps one function and gives three to the new `part.rs`.
    let (keep, f1, f2, f3) = (
        rs_fn("split_keep", 1),
        rs_fn("split_one", 2),
        rs_fn("split_two", 3),
        rs_fn("split_three", 4),
    );
    let s = two_commits(
        &[("big.rs", &join(&[&keep, &f1, &f2, &f3]))],
        &[
            ("big.rs", Some(&keep)),
            ("part.rs", Some(&join(&[&f1, &f2, &f3]))),
        ],
    );
    let m = model_of(&s);
    let (big, part) = (file_index(&m, "big.rs"), file_index(&m, "part.rs"));
    let from = hunks_of(&m, "big.rs");
    let to = hunks_of(&m, "part.rs");
    assert_eq!((from.len(), to.len()), (1, 1));
    assert_eq!(relation_edges(&m).len(), 1, "{:?}", m.edges);
    let e = relation_edges(&m)[0];
    assert_eq!(e.kind, EdgeKind::MovedFrom);
    assert_eq!((&e.from, &e.to), (&from[0].id, &to[0].id));
    assert_eq!(e.provenance, Provenance::Deterministic);
    assert_eq!(e.scope, None);
    assert_eq!(e.evidence_total, 3);
    // The old span then the new span of each item, in the order of the old side.
    assert_eq!(
        e.evidence,
        [
            span(big, SpanSide::Old, 5, 4),
            span(part, SpanSide::New, 0, 4),
            span(big, SpanSide::Old, 10, 4),
            span(part, SpanSide::New, 5, 4),
            span(big, SpanSide::Old, 15, 4),
            span(part, SpanSide::New, 10, 4),
        ]
    );
    assert!(m.graph.incomplete.is_empty());
    check(&s, &m);
}

#[test]
fn a_moved_function_is_labeled_moved_and_has_an_edge() {
    // The `moved_items` fixture: `same_offset` has a doc comment and an attribute
    // (6 lines) and goes from the top of `same/rs.rs` to its bottom.
    let s = review_testkit::moved_items();
    let m = model_of(&s);
    let hunks = hunks_of(&m, "same/rs.rs");
    assert_eq!(hunks.len(), 2);
    assert!(hunks.iter().all(|h| h.change_kind == ChangeKind::Moved));
    let same = file_index(&m, "same/rs.rs");
    let edge = m
        .edges
        .iter()
        .find(|e| e.kind == EdgeKind::MovedFrom && e.from == hunks[0].id)
        .expect("an edge from the removal");
    assert_eq!(edge.to, hunks[1].id);
    assert_eq!(edge.evidence_total, 1);
    assert_eq!(
        edge.evidence,
        [
            span(same, SpanSide::Old, 0, 6),
            span(same, SpanSide::New, 15, 6)
        ]
    );
    check(&s, &m);
}

#[test]
fn the_moved_items_fixture_has_the_edges_its_cases_name() {
    let s = review_testkit::moved_items();
    let m = model_of(&s);
    let mut got = move_edges(&m);
    got.sort();
    let want: Vec<(String, String, usize)> = [
        // Across Rust files, and the control in `src/`.
        ("cross/from.rs", "cross/to.rs", 1),
        ("src/ctl_from.rs", "src/ctl_to.rs", 1),
        // A decorated function and a class move together: two items, one edge.
        ("py/a.py", "py/b.py", 2),
        // The same file, from the top to the bottom.
        ("same/rs.rs", "same/rs.rs", 1),
        // A `t0` path has the edge too: an edge is a fact, not a label.
        ("build.rs", "src/lib_moved.rs", 1),
    ]
    .iter()
    .map(|(a, b, n)| ((*a).to_owned(), (*b).to_owned(), *n))
    .collect();
    let mut want = want;
    want.sort();
    assert_eq!(got, want);
    // The twin leaves two files and arrives in a third: no edge touches them.
    // Markdown is not parsed for items.
    for path in [
        "twin/a.rs",
        "twin/b.rs",
        "twin/c.rs",
        "notes/readme_moved.md",
    ] {
        let ids: Vec<&str> = hunks_of(&m, path).iter().map(|h| h.id.as_str()).collect();
        assert!(
            relation_edges(&m)
                .iter()
                .all(|e| !ids.contains(&e.from.as_str()) && !ids.contains(&e.to.as_str())),
            "{path} has an edge"
        );
    }
    check(&s, &m);
}

#[test]
fn a_t0_hunk_still_has_the_edge() {
    // `build.rs` is `t0`: its hunk stays `edit` (R61), and the edge to
    // `src/lib_moved.rs` exists all the same, because the bytes are equal.
    let s = review_testkit::moved_items();
    let m = model_of(&s);
    let from = hunks_of(&m, "build.rs");
    assert_eq!(from.len(), 1);
    assert_eq!(from[0].tier, Tier::T0);
    assert_eq!(from[0].change_kind, ChangeKind::Edit);
    let to = hunks_of(&m, "src/lib_moved.rs");
    assert_eq!(to.len(), 1);
    assert_eq!(to[0].change_kind, ChangeKind::Edit);
    let e: Vec<_> = m
        .edges
        .iter()
        .filter(|e| e.from == from[0].id && e.to == to[0].id)
        .collect();
    assert_eq!(e.len(), 1, "{:?}", m.edges);
    assert_eq!(e[0].kind, EdgeKind::MovedFrom);
    assert_eq!(e[0].evidence_total, 1);
}

#[test]
fn an_item_with_a_twin_in_a_t0_hunk_has_no_edge() {
    // The same function leaves `src/a.rs` and `build.rs` (`t0`) and arrives in
    // `src/c.rs`. The twin in the `t0` hunk is not eligible for a label, but it
    // counts: the key is not once among the removed items.
    let (keep_a, keep_b, keep_c, shift) = (
        rs_fn("twin_keep_a", 11),
        rs_fn("twin_keep_b", 12),
        rs_fn("twin_keep_c", 13),
        rs_fn("twin_shift", 14),
    );
    let s = two_commits(
        &[
            ("src/a.rs", &join(&[&keep_a, &shift])),
            ("build.rs", &join(&[&keep_b, &shift])),
            ("src/c.rs", &keep_c),
        ],
        &[
            ("src/a.rs", Some(&keep_a)),
            ("build.rs", Some(&keep_b)),
            ("src/c.rs", Some(&join(&[&keep_c, &shift]))),
        ],
    );
    let m = model_of(&s);
    assert_eq!(hunks_of(&m, "build.rs")[0].tier, Tier::T0);
    assert!(relation_edges(&m).is_empty(), "{:?}", m.edges);
    // The control: without the twin in `build.rs` the pair exists.
    let s = two_commits(
        &[
            ("src/a.rs", &join(&[&keep_a, &shift])),
            ("build.rs", &keep_b),
            ("src/c.rs", &keep_c),
        ],
        &[
            ("src/a.rs", Some(&keep_a)),
            ("build.rs", Some(&keep_b)),
            ("src/c.rs", Some(&join(&[&keep_c, &shift]))),
        ],
    );
    let m = model_of(&s);
    assert_eq!(
        move_edges(&m),
        [("src/a.rs".to_owned(), "src/c.rs".to_owned(), 1)]
    );
}

#[test]
fn a_flagged_hunk_still_has_the_edge() {
    // A bidi character in the moved function flags the added hunk. The edge
    // does not read flags.
    let (keep_a, keep_c) = (rs_fn("flag_keep_a", 21), rs_fn("flag_keep_c", 22));
    let shift =
        "fn flag_shift(count: u32) -> &'static str {\n    let s = \"x\u{202e}y\";\n    s\n}\n";
    let s = two_commits(
        &[
            ("src/a.rs", &join(&[&keep_a, shift])),
            ("src/c.rs", &keep_c),
        ],
        &[
            ("src/a.rs", Some(&keep_a)),
            ("src/c.rs", Some(&join(&[&keep_c, shift]))),
        ],
    );
    let m = model_of(&s);
    assert!(
        hunks_of(&m, "src/c.rs")
            .iter()
            .all(|h| h.flags.contains(&review_core::Flag::Bidi))
    );
    assert_eq!(
        move_edges(&m),
        [("src/a.rs".to_owned(), "src/c.rs".to_owned(), 1)]
    );
}

#[test]
fn a_moved_item_in_a_go_file_has_no_edge() {
    // Go has no grammar: no facts, no items. The control is the same text in Rust.
    let go = |name: &str| {
        format!("func {name}(count int) int {{\n\tshifted := count + 1\n\treturn shifted\n}}\n")
    };
    let (keep_a, keep_b, shift) = (go("keepA"), go("keepB"), go("shift"));
    let s = two_commits(
        &[("a.go", &join(&[&keep_a, &shift])), ("b.go", &keep_b)],
        &[
            ("a.go", Some(&keep_a)),
            ("b.go", Some(&join(&[&keep_b, &shift]))),
        ],
    );
    let m = model_of(&s);
    assert!(m.edges.is_empty(), "{:?}", m.edges);
    assert!(m.graph.incomplete.is_empty());
    let (ra, rb, rshift) = (rs_fn("keep_a", 1), rs_fn("keep_b", 2), rs_fn("shift", 3));
    let s = two_commits(
        &[("a.rs", &join(&[&ra, &rshift])), ("b.rs", &rb)],
        &[("a.rs", Some(&ra)), ("b.rs", Some(&join(&[&rb, &rshift])))],
    );
    assert_eq!(
        move_edges(&model_of(&s)),
        [("a.rs".to_owned(), "b.rs".to_owned(), 1)]
    );
}

#[test]
fn crlf_files_pair_by_trimmed_bytes_only_when_equal() {
    let crlf = |s: &str| s.replace('\n', "\r\n");
    let (keep_a, keep_b, shift) = (
        rs_fn("crlf_keep_a", 31),
        rs_fn("crlf_keep_b", 32),
        rs_fn("crlf_shift", 33),
    );
    let base_a = crlf(&join(&[&keep_a, &shift]));
    // Both sides CRLF: equal bytes pair, and the missing last line ending of the
    // added file is trimmed away.
    let moved_crlf = crlf(&shift);
    let moved_crlf_trimmed = moved_crlf.trim_end().to_owned();
    for added in [&moved_crlf, &moved_crlf_trimmed] {
        let s = two_commits(
            &[("a.rs", &base_a), ("b.rs", &crlf(&keep_b))],
            &[
                ("a.rs", Some(&crlf(&keep_a))),
                ("b.rs", Some(&format!("{}\r\n{}", crlf(&keep_b), added))),
            ],
        );
        let m = model_of(&s);
        assert_eq!(
            move_edges(&m),
            [("a.rs".to_owned(), "b.rs".to_owned(), 1)],
            "{added:?}"
        );
    }
    // CRLF on one side and LF on the other: the bytes inside the item differ.
    let s = two_commits(
        &[("a.rs", &base_a), ("b.rs", &keep_b)],
        &[
            ("a.rs", Some(&crlf(&keep_a))),
            ("b.rs", Some(&join(&[&keep_b, &shift]))),
        ],
    );
    let m = model_of(&s);
    assert!(relation_edges(&m).is_empty(), "{:?}", m.edges);
}

#[test]
fn items_that_look_moved_and_are_not_have_no_edge() {
    let (keep_a, keep_b) = (rs_fn("look_keep_a", 41), rs_fn("look_keep_b", 42));
    let shift = rs_fn("look_shift", 43);
    let one_line = "const LOOK_LIMIT: u32 = 7;\n";
    // A one-line item (R64's gate) does not pair.
    let s = two_commits(
        &[
            ("a.rs", &format!("{keep_a}\n{one_line}")),
            ("b.rs", &keep_b),
        ],
        &[
            ("a.rs", Some(&keep_a)),
            ("b.rs", Some(&format!("{keep_b}\n{one_line}"))),
        ],
    );
    assert!(relation_edges(&model_of(&s)).is_empty(), "one line");
    // A file that does not parse gives no items on either side.
    let broken = "fn broken( {\n";
    let s = two_commits(
        &[
            ("a.rs", &format!("{keep_a}\n{shift}\n{broken}")),
            ("b.rs", &keep_b),
        ],
        &[
            ("a.rs", Some(&format!("{keep_a}\n{broken}"))),
            ("b.rs", Some(&join(&[&keep_b, &shift]))),
        ],
    );
    assert!(relation_edges(&model_of(&s)).is_empty(), "parse error");
    // A twin in a `generated` file does not count (it is not parsed), so the
    // pair stays. The control without the generated file has the edge too.
    let config = "version = 1\ngenerated = ['gen/**']\n";
    let s = {
        let mut repo = RepoBuilder::new();
        repo.write(".review-tool/config.toml", config.as_bytes());
        repo.write("a.rs", join(&[&keep_a, &shift]).as_bytes());
        repo.write("b.rs", keep_b.as_bytes());
        repo.write("gen/g.rs", keep_a.as_bytes());
        let base = repo.commit("base");
        repo.write("a.rs", keep_a.as_bytes());
        repo.write("b.rs", join(&[&keep_b, &shift]).as_bytes());
        repo.write("gen/g.rs", join(&[&keep_a, &shift]).as_bytes());
        let head = repo.commit("head");
        Scenario { repo, base, head }
    };
    let m = model_of(&s);
    assert_eq!(
        move_edges(&m),
        [("a.rs".to_owned(), "b.rs".to_owned(), 1)],
        "{:?}",
        m.edges
    );
}

// ---- hostile input ----

/// `n` functions of two lines each, named for their file.
fn two_line_fns(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("fn {tag}{i}() {{\n}}\n")).collect()
}

#[test]
fn a_hundred_and_fifty_thousand_items_stop_at_the_cap() {
    // Three files of 50,000 two-line functions are deleted: 150,000 removed
    // items. The engine keeps the first 100,000 in file order and says so. Each
    // file is under the 1 MiB blob cap. The test takes about 4 s in a debug
    // build on an Apple M-series laptop, the same order as the M1.4 hostile test
    // `many_identical_hunks_group_and_stay_bounded` (2.7 s); the limit is 15 times
    // that so a busy runner does not fail it.
    let per_file = 50_000;
    let tags = ["a", "b", "c"];
    let texts: Vec<String> = tags.iter().map(|t| two_line_fns(t, per_file)).collect();
    assert!(texts.iter().all(|t| t.len() < 1024 * 1024));
    let mut repo = RepoBuilder::new();
    for (tag, text) in tags.iter().zip(&texts) {
        repo.write(format!("gen_{tag}.rs"), text.as_bytes());
    }
    let base = repo.commit("base");
    for tag in tags {
        repo.remove(format!("gen_{tag}.rs"));
    }
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let m = review_testkit::with_timeout(
        std::time::Duration::from_secs(60),
        "150,000 items",
        move || {
            let m = model_of(&s);
            (s, m)
        },
    );
    let (s, m) = m;
    assert_eq!(m.hunks.len(), 3);
    // The 150,000 removed functions are also 150,000 changed symbols, and the
    // node cap cuts them (R77).
    assert_eq!(m.graph.incomplete, ["move_items", "symbols_nodes"]);
    assert!(relation_edges(&m).is_empty());
    assert_eq!(move_edges(&m), [], "no moved_from edge past the cap");
    let _ = s;
}

#[test]
fn exactly_the_cap_is_not_incomplete() {
    // Two files of 50,000 items fill the cap exactly: nothing is dropped, so the
    // model is not incomplete. The test above has 50,000 more.
    let (a, b) = (two_line_fns("a", 50_000), two_line_fns("b", 50_000));
    let s = two_commits(
        &[("a.rs", &a), ("b.rs", &b)],
        &[("a.rs", None), ("b.rs", None)],
    );
    let m = review_testkit::with_timeout(
        std::time::Duration::from_secs(60),
        "100,000 items",
        move || model_of(&s),
    );
    // The 100,000 removed functions are changed symbols too: past 20,000 the
    // node cap says so (R77), and no move was dropped.
    assert_eq!(m.graph.incomplete, ["symbols_nodes"]);
}

// ---- governs (M1.5a Task 26, R72) ----

use review_core::escape_text;
use review_core::model::graph::{DocState, Scope};
use review_testkit::{
    Ent, Repeat, TreeEnt, WIDE_CHANGED, duplicate_names, ordered_root, tree_scenario,
    unsorted_tree, wide_directory,
};

const RULES: TreeEnt = TreeEnt::File(b"rules\n");

/// A scenario with `extra` in both commits plus the file `changed`, which gains
/// a line in `head`. `head_extra` applies on top of `head`.
fn governed(
    extra: &[(&str, TreeEnt)],
    head_extra: &[(&str, Option<TreeEnt>)],
    changed: &str,
) -> Scenario {
    let mut base: Vec<(&[u8], TreeEnt)> = extra.iter().map(|(p, e)| (p.as_bytes(), *e)).collect();
    base.push((changed.as_bytes(), TreeEnt::File(b"one\n")));
    let mut head: Vec<(&[u8], Option<TreeEnt>)> =
        vec![(changed.as_bytes(), Some(TreeEnt::File(b"one\ntwo\n")))];
    head.extend(head_extra.iter().map(|(p, e)| (p.as_bytes(), *e)));
    tree_scenario(&base, &head)
}

/// The docs that govern the hunks of the file at `path` (new path, else old),
/// as (doc path text, scope), sorted. One entry per edge.
fn governing(m: &Model, path: &str) -> Vec<(String, Scope)> {
    let index = file_index(m, path);
    let ids: Vec<&str> = m
        .hunks
        .iter()
        .filter(|h| h.file == index)
        .map(|h| h.id.as_str())
        .collect();
    let mut found: Vec<(String, Scope)> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Governs && ids.contains(&e.to.as_str()))
        .map(|e| {
            let node = m
                .nodes
                .iter()
                .find(|n| n.id == e.from)
                .unwrap_or_else(|| panic!("an edge from {} has no node", e.from));
            (
                node.path.clone(),
                e.scope.expect("a governs edge has a scope"),
            )
        })
        .collect();
    found.sort();
    found
}

fn dir(docs: &[&str]) -> Vec<(String, Scope)> {
    docs.iter()
        .map(|d| ((*d).to_owned(), Scope::Directory))
        .collect()
}

#[test]
fn governs_table() {
    // (name, files in both commits, head edits, changed file, docs that govern it)
    type Case<'a> = (
        &'a str,
        Vec<(&'a str, TreeEnt<'a>)>,
        Vec<(&'a str, Option<TreeEnt<'a>>)>,
        &'a str,
        Vec<&'a str>,
    );
    let cases: Vec<Case> = vec![
        (
            "nested docs, nearest first, both names",
            vec![
                ("AGENTS.md", RULES),
                ("a/CLAUDE.md", RULES),
                ("a/b/AGENTS.md", RULES),
                ("a/b/CLAUDE.md", RULES),
                ("a/other/AGENTS.md", RULES),
            ],
            vec![],
            "a/b/c/x.txt",
            vec!["AGENTS.md", "a/CLAUDE.md", "a/b/AGENTS.md", "a/b/CLAUDE.md"],
        ),
        (
            "both names in one directory",
            vec![("AGENTS.md", RULES), ("CLAUDE.md", RULES)],
            vec![],
            "x.txt",
            vec!["AGENTS.md", "CLAUDE.md"],
        ),
        (
            "a doc only at head does not govern",
            vec![],
            vec![("AGENTS.md", Some(RULES)), ("a/CLAUDE.md", Some(RULES))],
            "a/x.txt",
            vec![],
        ),
        (
            "a symlink named AGENTS.md is no doc",
            vec![
                ("AGENTS.md", TreeEnt::Symlink("CLAUDE.md")),
                ("CLAUDE.md", RULES),
                ("a/AGENTS.md", TreeEnt::Symlink("../CLAUDE.md")),
            ],
            vec![],
            "a/x.txt",
            vec!["CLAUDE.md"],
        ),
        (
            "a submodule named AGENTS.md is no doc",
            vec![("AGENTS.md", TreeEnt::Gitlink), ("a/CLAUDE.md", RULES)],
            vec![],
            "a/x.txt",
            vec!["a/CLAUDE.md"],
        ),
        (
            "a directory named AGENTS.md is no doc",
            vec![("AGENTS.md/note.txt", RULES), ("CLAUDE.md", RULES)],
            vec![],
            "a/x.txt",
            vec!["CLAUDE.md"],
        ),
        (
            "the names fold ASCII case and keep their bytes",
            vec![("agents.md", RULES), ("a/Claude.MD", RULES)],
            vec![],
            "a/x.txt",
            vec!["a/Claude.MD", "agents.md"],
        ),
        (
            "other names are no doc",
            vec![
                ("AGENTS.md.bak", RULES),
                ("AGENT.md", RULES),
                ("claude.md.txt", RULES),
            ],
            vec![],
            "x.txt",
            vec![],
        ),
    ];
    for (name, extra, head_extra, changed, expected) in cases {
        let s = governed(&extra, &head_extra, changed);
        let m = model_of(&s);
        assert_eq!(governing(&m, changed), dir(&expected), "{name}");
        // A node exists only if an edge uses it.
        assert_eq!(doc_nodes(&m).len(), expected.len(), "{name}");
        assert!(
            m.graph.incomplete.is_empty(),
            "{name}: {:?}",
            m.graph.incomplete
        );
        check(&s, &m);
    }
}

#[test]
fn a_directory_that_is_a_file_in_the_rules_tree_governs_nothing() {
    let s = tree_scenario(
        &[
            (b"a", TreeEnt::File(b"a plain file, not a doc\n")),
            (b"AGENTS.md", RULES),
        ],
        &[
            (b"a", None),
            (b"a/b/AGENTS.md", Some(RULES)),
            (b"a/b/x.txt", Some(TreeEnt::File(b"one\n"))),
        ],
    );
    let m = model_of(&s);
    // Only the root doc: `a` is a file at base, and the doc under it is head's.
    assert_eq!(governing(&m, "a/b/x.txt"), dir(&["AGENTS.md"]));
    assert_eq!(governing(&m, "a/b/AGENTS.md"), dir(&["AGENTS.md"]));
    assert_eq!(governing(&m, "a"), dir(&["AGENTS.md"]));
    assert_eq!(doc_nodes(&m).len(), 1);
    check(&s, &m);
}

#[test]
fn a_node_keeps_the_exact_bytes_of_the_name_in_the_tree() {
    let s = governed(
        &[("agents.md", RULES), ("a/Claude.MD", RULES)],
        &[],
        "a/x.txt",
    );
    let m = model_of(&s);
    let hex = |p: &str| p.bytes().map(|b| format!("{b:02x}")).collect::<String>();
    let mut got: Vec<(String, String)> = m
        .nodes
        .iter()
        .map(|n| (n.path.clone(), n.path_bytes_hex.clone()))
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![
            ("a/Claude.MD".to_owned(), hex("a/Claude.MD")),
            ("agents.md".to_owned(), hex("agents.md")),
        ]
    );
}

#[test]
fn a_chain_of_docs_keeps_the_nearest_eight_and_says_it_lost_some() {
    // Docs at the root and in l0 .. l8 (ten docs). The changed file is in l8.
    let dirs: Vec<String> = (0..9)
        .map(|n| {
            (0..=n)
                .map(|i| format!("l{i}"))
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect();
    let mut docs: Vec<String> = vec!["AGENTS.md".to_owned()];
    docs.extend(dirs.iter().map(|d| format!("{d}/AGENTS.md")));
    let changed = format!("{}/x.txt", dirs[8]);
    let extra: Vec<(&str, TreeEnt)> = docs.iter().map(|d| (d.as_str(), RULES)).collect();
    let s = governed(&extra, &[], &changed);
    let m = model_of(&s);
    let want: Vec<&str> = docs[2..].iter().map(String::as_str).collect();
    let mut want_sorted = want.clone();
    want_sorted.sort();
    assert_eq!(governing(&m, &changed), dir(&want_sorted));
    assert_eq!(m.nodes.len(), 8, "only the docs that govern are nodes");
    assert_eq!(m.graph.incomplete, vec!["docs_per_hunk".to_owned()]);
    check(&s, &m);
}

#[test]
fn exactly_eight_docs_lose_none() {
    let dirs: Vec<String> = (0..7)
        .map(|n| {
            (0..=n)
                .map(|i| format!("l{i}"))
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect();
    let mut docs: Vec<String> = vec!["AGENTS.md".to_owned()];
    docs.extend(dirs.iter().map(|d| format!("{d}/AGENTS.md")));
    let changed = format!("{}/x.txt", dirs[6]);
    let extra: Vec<(&str, TreeEnt)> = docs.iter().map(|d| (d.as_str(), RULES)).collect();
    let m = model_of(&governed(&extra, &[], &changed));
    assert_eq!(m.nodes.len(), 8);
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}

#[test]
fn nine_docs_in_one_directory_keep_eight() {
    // Case variants of one name sit in one directory: the order is by name.
    let names = [
        "AGENTS.md",
        "AGENTS.MD",
        "Agents.md",
        "aGENTS.md",
        "agents.md",
        "CLAUDE.md",
        "Claude.md",
        "claude.md",
        "ClAuDe.md",
    ];
    let extra: Vec<(&str, TreeEnt)> = names.iter().map(|n| (*n, RULES)).collect();
    let m = model_of(&governed(&extra, &[], "x.txt"));
    assert_eq!(m.nodes.len(), 8);
    assert_eq!(m.graph.incomplete, vec!["docs_per_hunk".to_owned()]);
    // AGENTS before CLAUDE, then by bytes: the last CLAUDE spelling is dropped.
    assert!(m.nodes.iter().all(|n| n.path != "claude.md"));
}

#[test]
fn a_doc_state_follows_the_changed_files() {
    let s = governed(
        &[
            ("AGENTS.md", TreeEnt::File(b"root\n")),
            ("a/CLAUDE.md", TreeEnt::File(b"a\n")),
            ("b/AGENTS.md", TreeEnt::File(b"b\n")),
            ("c/AGENTS.md", TreeEnt::File(b"c, moved\n")),
            ("a/x.txt", TreeEnt::File(b"x\n")),
            ("b/y.txt", TreeEnt::File(b"y\n")),
            ("c/z.txt", TreeEnt::File(b"z\n")),
        ],
        &[
            ("a/CLAUDE.md", Some(TreeEnt::File(b"a, edited\n"))),
            ("c/AGENTS.md", None),
            ("moved/AGENTS.md", Some(TreeEnt::File(b"c, moved\n"))),
            ("AGENTS.md", None),
            ("a/x.txt", Some(TreeEnt::File(b"x\nmore\n"))),
            ("b/y.txt", Some(TreeEnt::File(b"y\nmore\n"))),
            ("c/z.txt", Some(TreeEnt::File(b"z\nmore\n"))),
        ],
        "d/w.txt",
    );
    let m = model_of(&s);
    let state = |path: &str| {
        m.nodes
            .iter()
            .find(|n| n.path == path)
            .unwrap_or_else(|| panic!("no node {path}"))
            .state
    };
    // Deleted at the root, modified in a, unchanged in b, renamed away from c.
    assert_eq!(state("AGENTS.md"), DocState::Deleted);
    assert_eq!(state("a/CLAUDE.md"), DocState::Modified);
    assert_eq!(state("b/AGENTS.md"), DocState::Unchanged);
    assert_eq!(state("c/AGENTS.md"), DocState::Deleted);
    assert_eq!(governing(&m, "d/w.txt"), dir(&["AGENTS.md"]));
    assert_eq!(governing(&m, "a/x.txt"), dir(&["AGENTS.md", "a/CLAUDE.md"]));
    assert_eq!(governing(&m, "b/y.txt"), dir(&["AGENTS.md", "b/AGENTS.md"]));
    assert_eq!(governing(&m, "c/z.txt"), dir(&["AGENTS.md", "c/AGENTS.md"]));
    check(&s, &m);
}

#[test]
fn a_hunk_of_the_docs_own_file_is_not_governed_by_it() {
    let s = governed(
        &[
            ("AGENTS.md", TreeEnt::File(b"root\n")),
            ("a/AGENTS.md", TreeEnt::File(b"a\n")),
        ],
        &[
            ("AGENTS.md", Some(TreeEnt::File(b"root\nedited\n"))),
            ("a/AGENTS.md", Some(TreeEnt::File(b"a\nedited\n"))),
        ],
        "a/x.txt",
    );
    let m = model_of(&s);
    assert_eq!(governing(&m, "AGENTS.md"), vec![]);
    assert_eq!(governing(&m, "a/AGENTS.md"), dir(&["AGENTS.md"]));
    assert_eq!(governing(&m, "a/x.txt"), dir(&["AGENTS.md", "a/AGENTS.md"]));
    check(&s, &m);
}

#[test]
fn a_renamed_doc_does_not_govern_its_own_new_file() {
    let s = governed(
        &[(
            "AGENTS.md",
            TreeEnt::File(b"the root rules, long enough to pair\n"),
        )],
        &[
            ("AGENTS.md", None),
            (
                "docs/AGENTS.md",
                Some(TreeEnt::File(b"the root rules, long enough to pair\n")),
            ),
        ],
        "src/x.txt",
    );
    let m = model_of(&s);
    assert_eq!(governing(&m, "docs/AGENTS.md"), vec![]);
    assert_eq!(governing(&m, "src/x.txt"), dir(&["AGENTS.md"]));
    assert_eq!(m.nodes.len(), 1);
    assert_eq!(m.nodes[0].state, DocState::Deleted);
}

#[test]
fn each_hunk_gets_an_edge_with_its_own_span() {
    let old: String = (1..=30).map(|n| format!("line {n}\n")).collect();
    let new = old
        .replace("line 2\n", "line 2 edited\n")
        .replace("line 25\n", "line 25 edited\n");
    let s = tree_scenario(
        &[
            (b"AGENTS.md", RULES),
            (b"a/long.txt", TreeEnt::File(old.as_bytes())),
            (b"a/gone.txt", TreeEnt::File(b"one\ntwo\n")),
        ],
        &[
            (b"a/long.txt", Some(TreeEnt::File(new.as_bytes()))),
            (b"a/gone.txt", None),
        ],
    );
    let m = model_of(&s);
    let long = file_index(&m, "a/long.txt");
    let hunks = hunks_of(&m, "a/long.txt");
    assert_eq!(hunks.len(), 2);
    for h in hunks {
        let edge = m
            .edges
            .iter()
            .find(|e| e.kind == EdgeKind::Governs && e.to == h.id)
            .expect("an edge to each hunk");
        assert_eq!(edge.provenance, Provenance::Deterministic);
        assert_eq!(edge.scope, Some(Scope::Directory));
        assert_eq!(edge.evidence_total, 1);
        assert_eq!(
            edge.evidence,
            vec![span(long, SpanSide::New, h.new_start, h.new_len)]
        );
    }
    // A deleted file has no new lines: its edge points at the old side.
    let gone = file_index(&m, "a/gone.txt");
    let h = hunks_of(&m, "a/gone.txt")[0];
    let edge = m
        .edges
        .iter()
        .find(|e| e.kind == EdgeKind::Governs && e.to == h.id)
        .unwrap();
    assert_eq!(
        edge.evidence,
        vec![span(gone, SpanSide::Old, h.old_start, h.old_len)]
    );
    check(&s, &m);
}

#[test]
fn a_governs_edge_changes_no_hunk_field() {
    let with = model_of(&governed(&[("AGENTS.md", RULES)], &[], "x.txt"));
    let without = model_of(&governed(&[], &[], "x.txt"));
    assert_eq!(with.edges.len(), 1);
    assert_eq!(without.edges.len(), 0);
    // The same hunks, down to the id, tier and flags: only the graph differs (P4).
    assert_eq!(with.hunks, without.hunks);
}

#[test]
fn a_doc_name_with_a_mapped_character_is_a_doc() {
    // U+017F (long s) names `AGENTS.md` on a case-insensitive filesystem (R40,
    // ADR 0021): the doc counts, and its path keeps the exact bytes.
    let doc = "a/agent\u{17F}.md";
    let s = governed(&[(doc, RULES)], &[], "a/x.txt");
    let m = model_of(&s);
    assert_eq!(m.nodes.len(), 1, "{:?}", m.nodes);
    assert_eq!(m.nodes[0].path_bytes_hex, hex_of(doc));
    assert_eq!(m.edges.len(), 1, "{:?}", m.edges);
    assert_eq!(m.edges[0].kind, EdgeKind::Governs);
    assert_eq!(m.edges[0].from, m.nodes[0].id);
    check(&s, &m);
}

fn hex_of(p: &str) -> String {
    p.bytes().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn a_non_utf8_directory_name_is_escaped_with_exact_bytes() {
    let s = tree_scenario(
        &[
            (b"d\xff/AGENTS.md", RULES),
            (b"d\xff/x.txt", TreeEnt::File(b"one\n")),
        ],
        &[(b"d\xff/x.txt", Some(TreeEnt::File(b"one\ntwo\n")))],
    );
    let m = model_of(&s);
    assert_eq!(m.nodes.len(), 1);
    let node = &m.nodes[0];
    assert_eq!(node.path, escape_text(b"d\xff/AGENTS.md"));
    assert!(node.path.is_ascii(), "{}", node.path);
    assert_eq!(node.path_bytes_hex, "64ff2f4147454e54532e6d64");
    assert_eq!(m.edges.len(), 1);
    check(&s, &m);
}

#[test]
fn an_unsorted_tree_still_finds_the_doc() {
    let s = unsorted_tree();
    let m = model_of(&s);
    assert_eq!(
        governing(&m, "src/code.rs"),
        dir(&["AGENTS.md", "CLAUDE.md"])
    );
    assert!(m.graph.incomplete.is_empty());
}

/// A name that repeats in a directory of the rules tree is a malformed tree: one
/// entry is used, the same one whatever the order, and the graph says
/// `bad_object` (R34).
fn repeated_name_says_bad_object(which: Repeat) {
    let s = duplicate_names(which);
    let m = model_of(&s);
    assert_eq!(m.graph.incomplete, ["bad_object"]);
    check(&s, &m);
}

#[test]
fn a_repeated_doc_name_says_bad_object() {
    repeated_name_says_bad_object(Repeat::Doc);
}

#[test]
fn a_repeated_directory_name_in_the_rules_tree_says_bad_object() {
    repeated_name_says_bad_object(Repeat::Dir);
}

#[test]
fn a_repeated_name_of_a_doc_a_governs_entry_names_says_bad_object() {
    repeated_name_says_bad_object(Repeat::Named);
}

/// A rules tree with entries of one name in more than one kind (review G1). The
/// root is written as given and then in the reverse order, and both models must
/// be the same.
fn across_orders(root: &[(&str, Ent)]) -> Model {
    let (one, two) = (&b"one\n"[..], &b"one\ntwo\n"[..]);
    let forward = ordered_root(root, one, two);
    let mut reversed = root.to_vec();
    reversed.reverse();
    let backward = ordered_root(&reversed, one, two);
    let (a, b) = (model_of(&forward), model_of(&backward));
    check(&forward, &a);
    check(&backward, &b);
    let shape = |m: &Model| serde_json::to_string(&(&m.nodes, &m.edges, &m.graph)).expect("json");
    assert_eq!(shape(&a), shape(&b), "the order of the entries decided");
    a
}

const SRC: &[(&str, Ent)] = &[("x.txt", Ent::Edited)];

/// A name used by a blob and by an entry of another kind is a malformed tree:
/// the blob is kept, whatever the order, and the graph says `bad_object`.
fn doc_and(other: Ent) {
    let m = across_orders(&[
        ("AGENTS.md", Ent::File(b"rules\n")),
        ("AGENTS.md", other),
        ("src", Ent::Dir(SRC)),
    ]);
    assert_eq!(m.graph.incomplete, ["bad_object"]);
    assert_eq!(governing(&m, "src/x.txt"), dir(&["AGENTS.md"]));
}

#[test]
fn a_doc_name_used_by_a_blob_and_a_tree_says_bad_object_and_keeps_the_blob() {
    doc_and(Ent::Dir(&[("inner.md", Ent::File(b"inner\n"))]));
}

#[test]
fn a_doc_name_used_by_a_blob_and_a_symlink_says_bad_object() {
    doc_and(Ent::Symlink("elsewhere.md"));
}

#[test]
fn a_doc_name_used_by_a_blob_and_a_submodule_says_bad_object() {
    doc_and(Ent::Submodule);
}

#[test]
fn a_directory_name_used_by_a_tree_and_a_submodule_says_bad_object_and_follows_the_tree() {
    let with_doc: &[(&str, Ent)] = &[("x.txt", Ent::Edited), ("AGENTS.md", Ent::File(b"rules\n"))];
    let m = across_orders(&[("src", Ent::Dir(with_doc)), ("src", Ent::Submodule)]);
    assert_eq!(m.graph.incomplete, ["bad_object"]);
    assert_eq!(governing(&m, "src/x.txt"), dir(&["src/AGENTS.md"]));
}

/// Two `src` trees of different ids: the smaller id is followed, whichever comes
/// first. `with` has a doc and `without` has none, and the id of `without` is
/// the smaller (an id is a hash of fixed bytes, so it is the same on every run).
#[test]
fn a_directory_name_that_repeats_keeps_the_smaller_id_in_either_order() {
    let with: &[(&str, Ent)] = &[("x.txt", Ent::Edited), ("AGENTS.md", Ent::File(b"rules\n"))];
    let without: &[(&str, Ent)] = &[("other.txt", Ent::File(b"other\n"))];
    let m = across_orders(&[("src", Ent::Dir(with)), ("src", Ent::Dir(without))]);
    assert_eq!(m.graph.incomplete, ["bad_object"]);
    assert_eq!(
        governing(&m, "src/x.txt"),
        dir(&[]),
        "the larger id was kept"
    );
}

/// A name that no doc, directory or `[[governs]]` entry wants counts too: any
/// name that repeats in a directory is a malformed tree.
#[test]
fn a_name_nobody_wants_that_repeats_across_kinds_says_bad_object() {
    let inner: &[(&str, Ent)] = &[("a.txt", Ent::File(b"a\n"))];
    for other in [Ent::Dir(inner), Ent::Symlink("t"), Ent::Submodule] {
        let m = across_orders(&[
            ("notes.txt", Ent::File(b"notes\n")),
            ("notes.txt", other),
            ("src", Ent::Dir(SRC)),
        ]);
        assert_eq!(m.graph.incomplete, ["bad_object"]);
    }
    let m = across_orders(&[
        ("notes.txt", Ent::File(b"one\n")),
        ("notes.txt", Ent::File(b"two\n")),
        ("src", Ent::Dir(SRC)),
    ]);
    assert_eq!(m.graph.incomplete, ["bad_object"]);
}

/// The doc a `[[governs]]` entry names, used by a blob and by a tree.
#[test]
fn a_governs_doc_used_by_a_blob_and_a_tree_says_bad_object_and_keeps_the_blob() {
    const CONFIG: &[u8] =
        b"version = 1\n[[governs]]\ndoc = \"docs/STYLE.md\"\npaths = [\"src/**\"]\n";
    let rules_dir: &[(&str, Ent)] = &[("config.toml", Ent::File(CONFIG))];
    let docs: &[(&str, Ent)] = &[
        ("STYLE.md", Ent::File(b"style\n")),
        ("STYLE.md", Ent::Dir(&[("inner.md", Ent::File(b"inner\n"))])),
    ];
    let m = across_orders(&[
        (".review-tool", Ent::Dir(rules_dir)),
        ("docs", Ent::Dir(docs)),
        ("src", Ent::Dir(SRC)),
    ]);
    assert_eq!(m.graph.incomplete, ["bad_object"]);
    assert_eq!(
        governing(&m, "src/x.txt"),
        vec![("docs/STYLE.md".to_owned(), Scope::Glob)]
    );
}

/// Names compare by exact bytes: `agents.md` is not `AGENTS.md`, so two such
/// entries are not a repeat. Each is a doc under the ASCII fold (ADR 0021).
#[test]
fn names_that_differ_in_case_are_two_docs_and_no_repeat() {
    let m = across_orders(&[
        ("AGENTS.md", Ent::File(b"rules\n")),
        ("agents.md", Ent::File(b"rules two\n")),
        ("src", Ent::Dir(SRC)),
    ]);
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    assert_eq!(governing(&m, "src/x.txt"), dir(&["AGENTS.md", "agents.md"]));
}

// ---- [[governs]] entries ----

const GLOB_CONFIG: &[u8] = b"version = 1\n\
[[governs]]\ndoc = \"docs/STYLE.md\"\npaths = [\"src/**/*.txt\"]\n\
[[governs]]\ndoc = \"docs/MISSING.md\"\npaths = [\"src/**\"]\n\
[[governs]]\ndoc = \"docs/LINK.md\"\npaths = [\"src/**\"]\n\
[[governs]]\ndoc = \"AGENTS.md\"\npaths = [\"**/*.txt\"]\n";

fn glob_scenario() -> Scenario {
    tree_scenario(
        &[
            (b".review-tool/config.toml", TreeEnt::File(GLOB_CONFIG)),
            (b"docs/STYLE.md", RULES),
            (b"docs/LINK.md", TreeEnt::Symlink("STYLE.md")),
            (b"AGENTS.md", RULES),
            (b"src/a/x.txt", TreeEnt::File(b"one\n")),
            (b"other/y.txt", TreeEnt::File(b"one\n")),
            (b"other/z.rs", TreeEnt::File(b"one\n")),
        ],
        &[
            (b"src/a/x.txt", Some(TreeEnt::File(b"one\ntwo\n"))),
            (b"other/y.txt", Some(TreeEnt::File(b"one\ntwo\n"))),
            (b"other/z.rs", Some(TreeEnt::File(b"one\ntwo\n"))),
        ],
    )
}

#[test]
fn a_governs_entry_gives_a_glob_edge_and_directory_wins_a_tie() {
    let s = glob_scenario();
    let m = model_of(&s);
    assert_eq!(m.config.error, None);
    // `AGENTS.md` governs by directory and by glob: one edge, `directory`.
    assert_eq!(
        governing(&m, "src/a/x.txt"),
        vec![
            ("AGENTS.md".to_owned(), Scope::Directory),
            ("docs/STYLE.md".to_owned(), Scope::Glob),
        ]
    );
    assert_eq!(governing(&m, "other/y.txt"), dir(&["AGENTS.md"]));
    assert_eq!(governing(&m, "other/z.rs"), dir(&["AGENTS.md"]));
    // The absent doc and the symlink doc are no node.
    assert_eq!(m.nodes.len(), 2);
    check(&s, &m);
}

#[test]
fn two_entries_for_one_doc_give_one_edge_and_the_doc_is_not_governed_by_itself() {
    let config = b"version = 1\n\
        [[governs]]\ndoc = \"docs/STYLE.md\"\npaths = [\"src/**\"]\n\
        [[governs]]\ndoc = \"docs/STYLE.md\"\npaths = [\"**/*.md\", \"**/*.txt\"]\n";
    let s = tree_scenario(
        &[
            (b".review-tool/config.toml", TreeEnt::File(config)),
            (b"docs/STYLE.md", TreeEnt::File(b"style\n")),
            (b"src/a.txt", TreeEnt::File(b"one\n")),
        ],
        &[
            (b"docs/STYLE.md", Some(TreeEnt::File(b"style\nmore\n"))),
            (b"src/a.txt", Some(TreeEnt::File(b"one\ntwo\n"))),
        ],
    );
    let m = model_of(&s);
    assert_eq!(
        governing(&m, "src/a.txt"),
        vec![("docs/STYLE.md".to_owned(), Scope::Glob)]
    );
    assert_eq!(governing(&m, "docs/STYLE.md"), vec![]);
    assert_eq!(doc_nodes(&m).len(), 1);
    assert_eq!(doc_nodes(&m)[0].state, DocState::Modified);
    check(&s, &m);
}

#[test]
fn the_glob_meter_stops_glob_edges_for_later_paths() {
    let files: Vec<String> = (0..6).map(|n| format!("src/f{n}.txt")).collect();
    let config = b"version = 1\n[[governs]]\ndoc = \"docs/STYLE.md\"\npaths = [\"src/*.txt\"]\n";
    let base: Vec<(&[u8], TreeEnt)> =
        std::iter::once((&b".review-tool/config.toml"[..], TreeEnt::File(config)))
            .chain(std::iter::once((&b"docs/STYLE.md"[..], RULES)))
            .chain(
                files
                    .iter()
                    .map(|f| (f.as_bytes(), TreeEnt::File(b"one\n"))),
            )
            .collect();
    let head: Vec<(&[u8], Option<TreeEnt>)> = files
        .iter()
        .map(|f| (f.as_bytes(), Some(TreeEnt::File(&b"one\ntwo\n"[..]))))
        .collect();
    let s = tree_scenario(&base, &head);
    let model_with = |budget: u64| {
        let opts = Options {
            max_glob_work: budget,
            ..Options::default()
        };
        build_model(s.repo.path(), &s.base, &s.head, None, &opts)
            .unwrap_or_else(|e| panic!("build_model: {e}"))
    };
    let globbed = |m: &Model| -> Vec<usize> {
        files
            .iter()
            .enumerate()
            .filter(|(_, f)| !governing(m, f).is_empty())
            .map(|(i, _)| i)
            .collect()
    };
    let full: u64 = (1..40)
        .map(|k| 1u64 << k)
        .find(|b| model_with(*b).config.error.is_none())
        .expect("some budget is enough");
    let all: Vec<usize> = (0..6).collect();
    assert_eq!(globbed(&model_with(full)), all);
    let mut last = 0;
    for step in 1..=32 {
        let m = model_with(full / 32 * step);
        let got = globbed(&m);
        // The files that got an edge are a prefix of the file order.
        assert_eq!(got, all[..got.len()].to_vec(), "budget step {step}");
        assert!(got.len() >= last, "more budget never gives fewer edges");
        last = got.len();
        if got.len() < all.len() {
            assert_eq!(m.config.error.as_deref(), Some("glob_work_exceeded"));
            // No second reason: the graph does not name the meter.
            assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
        }
    }
    // The smallest budget is spent by the first file.
    assert_eq!(globbed(&model_with(1)).len(), 0);
}

// ---- hostile and large trees ----

#[test]
fn a_directory_of_100000_entries_is_cut_at_65536_with_dir_entries() {
    let s = review_testkit::with_timeout(
        std::time::Duration::from_secs(60),
        "build the wide directory",
        || wide_directory(100_000, 65_535),
    );
    let m = model_of(&s);
    // The 65,536th entry is `CLAUDE.md` and is read. The next is `AGENTS.md`
    // and is not.
    assert_eq!(governing(&m, WIDE_CHANGED), dir(&["big/CLAUDE.md"]));
    assert_eq!(m.graph.incomplete, vec!["dir_entries".to_owned()]);
}

#[test]
fn a_directory_of_exactly_the_cap_is_not_incomplete() {
    let s = wide_directory(65_536, 65_534);
    let m = model_of(&s);
    assert_eq!(
        governing(&m, WIDE_CHANGED),
        dir(&["big/AGENTS.md", "big/CLAUDE.md"])
    );
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}

// ---- I4: the rules commit, not head ----

#[test]
fn rules_come_from_the_rules_commit_not_head() {
    let mut repo = RepoBuilder::new();
    repo.write("src/a.txt", b"one\n");
    repo.write("AGENTS.md", b"base doc\n");
    let base = repo.commit("base");
    // An unrelated commit with another doc set.
    repo.git(&["checkout", "--quiet", "-b", "rules"]);
    repo.remove("AGENTS.md");
    repo.write("CLAUDE.md", b"rules doc\n");
    repo.write("src/CLAUDE.md", b"src rules doc\n");
    let rules = repo.commit("rules");
    repo.git(&["checkout", "--quiet", "-b", "feature", &base]);
    repo.write("src/a.txt", b"one\ntwo\n");
    repo.write("CLAUDE.md", b"head only doc\n");
    repo.write("src/AGENTS.md", b"head only doc\n");
    let head = repo.commit("head");
    let s = Scenario {
        repo,
        base: base.clone(),
        head: head.clone(),
    };

    // Default: `base` is the rules commit. Docs at head do not govern.
    let m = model_of(&s);
    assert_eq!(governing(&m, "src/a.txt"), dir(&["AGENTS.md"]));
    // Explicit: the rules commit's docs govern, and neither base's nor head's.
    let m = build_model(
        s.repo.path(),
        &base,
        &head,
        Some(&rules),
        &Options::default(),
    )
    .unwrap_or_else(|e| panic!("build_model: {e}"));
    assert_eq!(
        governing(&m, "src/a.txt"),
        dir(&["CLAUDE.md", "src/CLAUDE.md"])
    );
    check_conservation(s.repo.path(), &m, &Options::default())
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
}

// ---- a rules tree that lies (R34): degrade, keep the rest ----

use review_testkit::{Lie, lying_rules};

fn model_with_rules(s: &Scenario, rules: &str) -> Model {
    build_model(
        s.repo.path(),
        &s.base,
        &s.head,
        Some(rules),
        &Options::default(),
    )
    .unwrap_or_else(|e| panic!("build_model: {e}"))
}

fn check_with(s: &Scenario, m: &Model) {
    check_conservation(s.repo.path(), m, &Options::default())
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
}

#[test]
fn a_lying_directory_entry_degrades_governs_and_the_rest_of_the_model_is_built() {
    let (s, rules) = lying_rules(Lie::Directory);
    let m = model_with_rules(&s, &rules);
    // `src` names a blob: no entries and no docs there, and no error. The
    // other hunks keep their edges.
    assert_eq!(
        governing(&m, "src/a.txt"),
        vec![
            ("AGENTS.md".to_owned(), Scope::Directory),
            ("docs/STYLE.md".to_owned(), Scope::Glob),
        ]
    );
    assert_eq!(
        governing(&m, "ok/b.txt"),
        vec![
            ("AGENTS.md".to_owned(), Scope::Directory),
            ("docs/STYLE.md".to_owned(), Scope::Glob),
            ("ok/CLAUDE.md".to_owned(), Scope::Directory),
        ]
    );
    // The `[[governs]]` doc behind the lying entry is not a node.
    assert!(m.nodes.iter().all(|n| n.path != "src/STYLE.md"));
    assert_eq!(m.graph.incomplete, vec!["bad_object".to_owned()]);
    check_with(&s, &m);
}

#[test]
fn a_lying_doc_entry_is_no_doc_and_degrades_governs() {
    let (s, rules) = lying_rules(Lie::Doc);
    let m = model_with_rules(&s, &rules);
    // `AGENTS.md` has a file mode and names a tree. `CLAUDE.md` is fine.
    assert_eq!(
        governing(&m, "src/a.txt"),
        vec![
            ("CLAUDE.md".to_owned(), Scope::Directory),
            ("docs/STYLE.md".to_owned(), Scope::Glob),
        ]
    );
    assert!(m.nodes.iter().all(|n| n.path != "AGENTS.md"));
    assert_eq!(m.graph.incomplete, vec!["bad_object".to_owned()]);
    check_with(&s, &m);
}

#[test]
fn a_rules_tree_that_does_not_lie_has_no_bad_object() {
    let s = governed(
        &[("AGENTS.md", RULES), ("a/CLAUDE.md", RULES)],
        &[],
        "a/x.txt",
    );
    assert!(model_of(&s).graph.incomplete.is_empty());
}

// ---- review findings on M1.5a ----

/// The span of the one `governs` edge to a hunk of the file at `path`, and the
/// file's hunk.
fn governs_span(m: &Model, path: &str) -> Span {
    let index = file_index(m, path);
    let ids: Vec<&str> = m
        .hunks
        .iter()
        .filter(|h| h.file == index)
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(ids.len(), 1, "{path}: one hunk");
    let found: Vec<&review_core::model::graph::Edge> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Governs && e.to == ids[0])
        .collect();
    assert_eq!(found.len(), 1, "{path}: one governs edge");
    assert_eq!(found[0].evidence.len(), 1);
    found[0].evidence[0]
}

// F1: a hunk with no lines of an added file has no old side, and one of a
// deleted file has no new side. The span lives on the side the file has, and
// the verifier accepts it.

#[test]
fn an_added_binary_and_an_added_empty_file_under_a_doc_pass_the_verifier() {
    let mut repo = RepoBuilder::new();
    repo.write("AGENTS.md", b"rules\n");
    repo.write("a.txt", b"one\n");
    let base = repo.commit("base");
    repo.write("img.bin", b"\x00\x01\x02binary\x00");
    repo.write("empty.txt", b"");
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let m = model_of(&s);
    check(&s, &m);
    for path in ["img.bin", "empty.txt"] {
        let span = governs_span(&m, path);
        assert_eq!(span.side, SpanSide::New, "{path}");
        assert_eq!((span.start, span.len), (0, 0), "{path}");
    }
}

#[test]
fn an_added_symlink_and_an_added_submodule_under_a_doc_pass_the_verifier() {
    let rules = TreeEnt::File(b"rules\n");
    let s = tree_scenario(
        &[(b"AGENTS.md", rules), (b"a.txt", TreeEnt::File(b"one\n"))],
        &[
            (b"link", Some(TreeEnt::Symlink("a.txt"))),
            (b"sub", Some(TreeEnt::Gitlink)),
        ],
    );
    let m = model_of(&s);
    check(&s, &m);
    for path in ["link", "sub"] {
        assert_eq!(governs_span(&m, path).side, SpanSide::New, "{path}");
    }
}

#[test]
fn a_deleted_binary_a_deleted_empty_file_and_a_rename_pass_the_verifier() {
    let mut repo = RepoBuilder::new();
    repo.write("AGENTS.md", b"rules\n");
    repo.write("img.bin", b"\x00\x01\x02binary\x00");
    repo.write("empty.txt", b"");
    repo.write("old/name.txt", b"one\ntwo\nthree\nfour\n");
    let base = repo.commit("base");
    repo.remove("img.bin");
    repo.remove("empty.txt");
    repo.remove("old/name.txt");
    repo.write("new/name.txt", b"one\ntwo\nthree\nfour\n");
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let m = model_of(&s);
    // A file with no new side has its span on the old side.
    for path in ["img.bin", "empty.txt"] {
        assert_eq!(governs_span(&m, path).side, SpanSide::Old, "{path}");
    }
    // A pure rename has both sides and no lines: the new side.
    let renamed = governs_span(&m, "new/name.txt");
    assert_eq!(renamed.side, SpanSide::New);
    assert_eq!((renamed.start, renamed.len), (0, 0));
    check(&s, &m);
}

// F2: a subtree of the rules tree whose object does not decode (or cannot be
// read after a good header) lies like a wrong entry kind (R34): no entries, no
// docs, `bad_object`, and the model is built. Only the path to the rules config
// fails closed.

use review_testkit::{corrupt_base, corrupt_rules};

#[test]
fn a_corrupt_subtree_in_an_explicit_rules_tree_degrades_governs() {
    let (s, rules) = corrupt_rules();
    let m = model_with_rules(&s, &rules);
    assert_eq!(governing(&m, "src/a.txt"), dir(&["AGENTS.md"]));
    assert_eq!(
        governing(&m, "ok/b.txt"),
        dir(&["AGENTS.md", "ok/CLAUDE.md"])
    );
    assert_eq!(m.graph.incomplete, vec!["bad_object".to_owned()]);
    check_with(&s, &m);
}

#[test]
fn a_corrupt_subtree_in_the_base_tree_degrades_governs_when_the_diff_never_reads_it() {
    let s = corrupt_base();
    let m = model_of(&s);
    assert_eq!(governing(&m, "src/a.txt"), dir(&["AGENTS.md"]));
    assert_eq!(
        governing(&m, "ok/b.txt"),
        dir(&["AGENTS.md", "ok/CLAUDE.md"])
    );
    assert_eq!(m.graph.incomplete, vec!["bad_object".to_owned()]);
    check_with(&s, &m);
}

// F3: the verifier's edge cap comes from the hunks of the model. `max_hunks`
// counts line hunks only, and a file past it gets a hunk of no lines that can
// have up to eight `governs` edges.

#[test]
fn forty_files_under_two_docs_with_max_hunks_one_pass_the_verifier() {
    let mut repo = RepoBuilder::new();
    repo.write("AGENTS.md", b"rules\n");
    repo.write("CLAUDE.md", b"rules\n");
    for i in 0..40 {
        repo.write(format!("f{i:02}.txt"), b"one\n");
    }
    let base = repo.commit("base");
    for i in 0..40 {
        repo.write(format!("f{i:02}.txt"), b"one\ntwo\n");
    }
    let head = repo.commit("head");
    let opts = Options {
        max_hunks: 1,
        ..Options::default()
    };
    let m = build_model(repo.path(), &base, &head, None, &opts)
        .unwrap_or_else(|e| panic!("build_model: {e}"));
    // The test is not vacuous: 80 `governs` edges, past `max_hunks * 64`.
    assert_eq!(m.edges.len(), 80);
    assert!(m.edges.len() > opts.max_hunks * 64);
    check_conservation(repo.path(), &m, &opts)
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
}

// F4: an item is read from each side that parsed clean, whatever the other
// side did (R71). A file whose new side has a syntax error still has its old
// side's items, so a twin in it is counted.

const DUP: &str = "fn dup(a: u32) -> u32 {\n    let b = a + 1;\n    b\n}\n";

/// `x.rs` and `y.rs` hold `DUP` at base. `x.rs` loses it and its new side does
/// not parse. `y.rs` loses it (`y_loses`), and `z.rs` gains it.
fn twin_in_a_broken_file(y_loses: bool) -> Scenario {
    let keep = |tag: &str, n: u32| format!("fn keep{tag}() {{\n    let q = {n};\n}}\n");
    let x_old = format!("{}\n{DUP}", keep("x", 1));
    let y_old = if y_loses {
        format!("{}\n{DUP}", keep("y", 2))
    } else {
        keep("y", 2)
    };
    let x_new = format!("{}\nfn broken( {{\n", keep("x", 1));
    let y_new = keep("y", 2);
    let z_new = format!("{}\n{DUP}", keep("z", 3));
    two_commits(
        &[("x.rs", &x_old), ("y.rs", &y_old), ("z.rs", &keep("z", 3))],
        &[
            ("x.rs", Some(&x_new)),
            ("y.rs", Some(&y_new)),
            ("z.rs", Some(&z_new)),
        ],
    )
}

#[test]
fn a_twin_in_a_file_whose_new_side_does_not_parse_is_counted() {
    // `dup` leaves `x.rs` (new side unparsed) and `y.rs`, and enters `z.rs`.
    // The old side of `x.rs` parsed clean, so its item counts: the key is twice
    // among the removed items, and nothing pairs.
    let s = twin_in_a_broken_file(true);
    let m = model_of(&s);
    assert!(
        m.not_analyzed.iter().any(|n| n.path == "x.rs"),
        "the new side of x.rs is unparsed: {:?}",
        m.not_analyzed
    );
    assert_eq!(move_edges(&m), [], "{:?}", m.edges);
    check(&s, &m);
}

#[test]
fn an_item_of_the_clean_old_side_of_a_file_with_a_broken_new_side_still_moves() {
    // The control: `dup` leaves `x.rs` only, so it pairs with the one in
    // `z.rs`, from the old side of a file whose new side is unparsed.
    let s = twin_in_a_broken_file(false);
    let m = model_of(&s);
    assert_eq!(move_edges(&m), [("x.rs".to_owned(), "z.rs".to_owned(), 1)]);
    check(&s, &m);
}

#[test]
fn past_the_item_cap_no_moved_from_edge_is_emitted() {
    // `a.rs` has 60,000 two-line items, all removed, and `b.rs` gains the first
    // three of them. `c.rs` has 50,000 more removed items, of which only 39,997
    // fit under the cap of 100,000. The first three of `a.rs` pair with `b.rs`
    // among the kept items, but the dropped items were never counted, so the
    // pairing could be false: no `moved_from` edge at all, and `move_items`.
    let a = two_line_fns("a", 60_000);
    let b = two_line_fns("a", 3);
    let c = two_line_fns("c", 50_000);
    assert!([&a, &c].iter().all(|t| t.len() < 1024 * 1024));
    let s = two_commits(
        &[("a.rs", &a), ("c.rs", &c)],
        &[("a.rs", None), ("b.rs", Some(&b)), ("c.rs", None)],
    );
    let m = review_testkit::with_timeout(
        std::time::Duration::from_secs(60),
        "item cap with pairs",
        move || (model_of(&s), s),
    );
    let (m, s) = m;
    assert_eq!(m.graph.incomplete, ["move_items", "symbols_nodes"]);
    assert_eq!(move_edges(&m), [], "{:?}", m.edges);
    // A model with `move_items` and no `moved_from` edge is honest (G3): the
    // verifier rebuilds it and agrees.
    review_testkit::with_timeout(
        std::time::Duration::from_secs(120),
        "check the item cap model",
        move || check(&s, &m),
    );
}

#[test]
fn a_twin_in_a_file_over_the_parse_cap_is_invisible_and_the_edge_stays() {
    // Issue #85, pinned: a side over the parse cap (1 MiB) is not parsed, so it
    // has no items, and a removed twin in it is not counted. `dup` leaves `x.rs`
    // and `y.rs` and enters `z.rs`; the pair `y.rs` to `z.rs` has an edge although
    // the twin in `x.rs` makes it ambiguous. `x.rs` says why it was not read
    // (`not_analyzed`). The edge is a statement about equal bytes. When #85 is
    // fixed this test changes: the edge goes.
    let pad = "// padding\n".repeat(120_000);
    let keep = |tag: &str| format!("fn keep{tag}() {{\n    let q = 1;\n}}\n");
    let x_old = format!("{pad}{}\n{DUP}", keep("x"));
    let x_new = format!("{pad}{}", keep("x"));
    assert!(x_old.len() > 1024 * 1024);
    let s = two_commits(
        &[
            ("x.rs", &x_old),
            ("y.rs", &format!("{}\n{DUP}", keep("y"))),
            ("z.rs", &keep("z")),
        ],
        &[
            ("x.rs", Some(&x_new)),
            ("y.rs", Some(&keep("y"))),
            ("z.rs", Some(&format!("{}\n{DUP}", keep("z")))),
        ],
    );
    let opts = Options {
        max_blob_bytes: 4 * 1024 * 1024,
        ..Options::default()
    };
    let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts)
        .unwrap_or_else(|e| panic!("build_model: {e}"));
    assert!(
        m.not_analyzed.iter().any(|n| n.path == "x.rs"),
        "{:?}",
        m.not_analyzed
    );
    assert_eq!(move_edges(&m), [("y.rs".to_owned(), "z.rs".to_owned(), 1)]);
    check_conservation(s.repo.path(), &m, &opts)
        .unwrap_or_else(|e| panic!("check_conservation: {e}"));
}

// ---- more hostile and scale cases (M1.5a review) ----

/// `n` files with one identical edit each (a license header added) and `n / 2`
/// pairs of files with a function that moves from the first to the second.
fn flood(n: usize) -> Scenario {
    let mut repo = RepoBuilder::new();
    let body = |i: usize| format!("fn body{i}() {{\n    let v = {i};\n}}\n");
    let keep = |i: usize| format!("fn keep{i}() {{\n    let k = {i};\n}}\n");
    let stay = |i: usize| format!("fn stay{i}() {{\n    let s = {i};\n}}\n");
    let moved = |i: usize| format!("fn moved{i}() {{\n    let w = {i};\n    let z = {i};\n}}\n");
    for i in 0..n {
        repo.write(format!("f{i:05}.rs"), body(i).as_bytes());
    }
    for i in 0..n / 2 {
        repo.write(
            format!("m{i:05}.rs"),
            join(&[&keep(i), &moved(i)]).as_bytes(),
        );
        repo.write(format!("n{i:05}.rs"), stay(i).as_bytes());
    }
    let base = repo.commit("base");
    for i in 0..n {
        let text = format!("// Licensed under the Example Public Licence\n{}", body(i));
        repo.write(format!("f{i:05}.rs"), text.as_bytes());
    }
    for i in 0..n / 2 {
        repo.write(format!("m{i:05}.rs"), keep(i).as_bytes());
        repo.write(
            format!("n{i:05}.rs"),
            join(&[&stay(i), &moved(i)]).as_bytes(),
        );
    }
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

#[test]
fn a_flood_of_identical_edits_and_moves_stays_bounded_and_deterministic() {
    // 5,000 files with the same header edit and 2,500 move pairs (10,000 line
    // hunks): edges are a star for the group and one for each pair. About 22 s
    // in a debug build on an Apple M-series laptop, with two builds and the
    // verifier; the limit is 120 s.
    let n = 5_000;
    let (m, m2, s) = review_testkit::with_timeout(
        std::time::Duration::from_secs(120),
        "a flood of hunks",
        move || {
            let s = flood(n);
            let opts = Options {
                max_hunks: 20_000,
                ..Options::default()
            };
            let build = |s: &Scenario| {
                build_model(s.repo.path(), &s.base, &s.head, None, &opts)
                    .unwrap_or_else(|e| panic!("build_model: {e}"))
            };
            let (m, m2) = (build(&s), build(&s));
            check_conservation(s.repo.path(), &m, &opts)
                .unwrap_or_else(|e| panic!("check_conservation: {e}"));
            (m, m2, s)
        },
    );
    let _ = s;
    assert_eq!(m.hunks.len(), n + n / 2 * 2);
    assert!(
        m.edges.len() <= 3 * m.hunks.len(),
        "{} edges",
        m.edges.len()
    );
    let count = |k: EdgeKind| m.edges.iter().filter(|e| e.kind == k).count();
    assert_eq!(count(EdgeKind::SameEditAs), n - 1, "a star, not a clique");
    assert_eq!(count(EdgeKind::MovedFrom), n / 2);
    for e in &m.edges {
        // At most 32 evidence items (pairs of spans) for each edge.
        let items = if e.kind == EdgeKind::MovedFrom {
            e.evidence.len() / 2
        } else {
            e.evidence.len()
        };
        assert!(items <= 32, "{:?}: {items} evidence items", e.kind);
    }
    assert_eq!(m.to_json(), m2.to_json(), "two builds are byte-identical");
}

#[test]
fn a_doc_in_a_directory_with_invalid_utf8_and_a_control_character_is_escaped() {
    let dir: &[u8] = b"d\xff\x07\x1b/";
    let doc = [dir, b"AGENTS.md"].concat();
    let file = [dir, b"x.txt"].concat();
    let s = tree_scenario(
        &[(&doc, RULES), (&file, TreeEnt::File(b"one\n"))],
        &[(&file, Some(TreeEnt::File(b"one\ntwo\n")))],
    );
    let m = model_of(&s);
    assert_eq!(m.nodes.len(), 1);
    let node = &m.nodes[0];
    assert_eq!(node.path, escape_text(&doc));
    assert!(
        node.path
            .bytes()
            .all(|b| b.is_ascii() && !b.is_ascii_control()),
        "no raw control byte or non-ASCII byte in {:?}",
        node.path
    );
    assert_eq!(node.path_bytes_hex, "64ff071b2f4147454e54532e6d64");
    assert_eq!(m.edges.len(), 1);
    let json = m.to_json();
    assert!(!json.bytes().any(|b| b.is_ascii_control() && b != b'\n'));
    check(&s, &m);
}

#[test]
fn a_python_decorated_function_cut_by_a_hunk_edge_is_not_a_moved_item() {
    let deco = "@cache\n";
    let target =
        |tag: &str| format!("def {tag}(value):\n    result = value + 1\n    return result\n");
    let keep = "def keep(value):\n    return value\n";
    // The control: the decorator and the function leave `a.py` together and
    // enter `b.py`: one item, one edge.
    let whole = format!("{deco}{}", target("target"));
    let s = two_commits(
        &[
            ("a.py", &format!("{keep}\n{whole}")),
            ("b.py", "def other(value):\n    return -value\n"),
        ],
        &[
            ("a.py", Some(keep)),
            (
                "b.py",
                Some(&format!("def other(value):\n    return -value\n\n{whole}")),
            ),
        ],
    );
    let m = model_of(&s);
    assert_eq!(move_edges(&m), [("a.py".to_owned(), "b.py".to_owned(), 1)]);
    check(&s, &m);
    // The decorator stays in `a.py` and a hunk edge falls between it and the
    // function: the item that began before the hunk is a changed item, not a
    // removed one, so nothing pairs with the item that enters `b.py`, with the
    // decorator or without it (the function alone has the bytes of the part
    // inside the hunk).
    for entering in [format!("{deco}{}", target("target")), target("target")] {
        let s = two_commits(
            &[
                ("a.py", &format!("{keep}\n{deco}{}", target("target"))),
                ("b.py", "def other(value):\n    return -value\n"),
            ],
            &[
                (
                    "a.py",
                    Some(&format!("{keep}\n{deco}def replaced():\n    return 0\n")),
                ),
                (
                    "b.py",
                    Some(&format!(
                        "def other(value):\n    return -value\n\n{entering}"
                    )),
                ),
            ],
        );
        let m = model_of(&s);
        assert_eq!(move_edges(&m), [], "{entering:?}: {:?}", m.edges);
        check(&s, &m);
    }
}

#[test]
fn no_two_edges_of_any_fixture_share_a_kind_a_from_and_a_to() {
    // The verifier's order is strict on (kind, from, to), so a second edge for
    // one triple with another provenance or evidence would be refused as
    // `graph_order`. The engine cannot make one: a group edge is made once for
    // each hunk (`seen`), a hunk is in one group, `moved_from` has one edge for
    // each (from, to) hunk pair, and a `governs` edge is made once for each
    // (doc slot, hunk). This runs every fixture the testkit lists as git-safe.
    let mut built = 0;
    for (name, s) in review_testkit::git_safe_scenarios() {
        let Ok(m) = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()) else {
            continue;
        };
        built += 1;
        let mut keys: Vec<(u8, &str, &str)> = m
            .edges
            .iter()
            .map(|e| (e.kind.rank(), e.from.as_str(), e.to.as_str()))
            .collect();
        let all = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), all, "{name}: two edges share (kind, from, to)");
    }
    assert!(built >= 30, "only {built} fixtures built");
}
