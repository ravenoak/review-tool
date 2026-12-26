//! The change graph in the public model (M1.5a, ADR 0024, R68 to R74).

use review_core::{Options, build_model};
use review_testkit::{RepoBuilder, Scenario};

/// One file, edited in place: no move, no group, no doc.
fn simple() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("src/lib.rs", b"fn one() {}\n");
    let base = repo.commit("base");
    repo.write("src/lib.rs", b"fn one() {}\nfn two() {}\n");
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
    let from_c13: Vec<_> = m.edges.iter().filter(|e| e.from == c13).collect();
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
    assert_eq!(m.edges.len(), 12, "no other edge exists");
    assert!(m.nodes.is_empty());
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
    assert_eq!(m.edges.len(), 12);
    for path in ["calls/c12.rs", "calls/other.rs"] {
        let id = hunk_id(&m, path);
        assert!(
            m.edges.iter().all(|e| e.from != id && e.to != id),
            "{path} has an edge"
        );
    }
}

#[test]
fn the_group_edges_carry_the_new_side_spans_of_both_hunks() {
    let s = review_testkit::mechanical_group_with_deviant();
    let m = model_of(&s);
    assert_eq!(m.edges.len(), 12);
    let rep = member_ids(&m).into_iter().min().expect("members");
    let rep_hunk = m.hunks.iter().find(|h| h.id == rep).expect("rep hunk");
    let want = |h: &review_core::model::ModelHunk| review_core::model::graph::Span {
        file: h.file,
        side: SpanSide::New,
        start: h.new_start,
        len: h.new_len,
    };
    for e in &m.edges {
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
    assert_eq!(m.edges.len(), 1, "{:?}", m.edges);
    let e = &m.edges[0];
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
            m.edges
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
    assert!(m.edges.is_empty(), "{:?}", m.edges);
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
    assert!(m.edges.is_empty(), "{:?}", m.edges);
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
    assert!(model_of(&s).edges.is_empty(), "one line");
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
    assert!(model_of(&s).edges.is_empty(), "parse error");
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
    assert_eq!(m.graph.incomplete, ["move_items"]);
    assert!(m.edges.is_empty());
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
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}
