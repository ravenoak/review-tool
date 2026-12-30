//! Clause nodes and `in_clause` edges in the model (M3.1, Task 50): the stage
//! that reads the changed governance Markdown files, the gate that picks them,
//! the reasons of its bounds and the parse budget it shares with tree-sitter
//! (R56). The tests of the caps that need crate-private counters are unit tests
//! in `src/model/clause_stage.rs`.
//!
//! Every fixture is synthetic, with invented names.

use review_core::model::graph::{BlockKind, Container, DocState, Edge, EdgeKind, Node, NodeKind};
use review_core::model::graph::{Provenance, SpanSide};
use review_core::model::{CONFIG_PATH, ContentKind, Model, Reason};
use review_core::{Options, build_model, check_conservation};
use review_testkit::{RepoBuilder, Scenario};

fn build(s: &Scenario, opts: &Options) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, opts)
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

/// The model of `s`, which `check_conservation` accepts.
fn checked(s: &Scenario, opts: &Options) -> Model {
    let m = build(s, opts);
    check_conservation(s.repo.path(), &m, opts).unwrap_or_else(|e| panic!("check: {e}"));
    m
}

fn clauses(m: &Model) -> Vec<&Node> {
    m.nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Clause)
        .collect()
}

fn in_clause(m: &Model) -> Vec<&Edge> {
    m.edges
        .iter()
        .filter(|e| e.kind == EdgeKind::InClause)
        .collect()
}

fn matches(m: &Model) -> Vec<&Edge> {
    m.edges
        .iter()
        .filter(|e| e.kind == EdgeKind::ClauseMatches)
        .collect()
}

fn at<'a>(m: &'a Model, path: &str) -> Vec<&'a Node> {
    clauses(m).into_iter().filter(|n| n.path == path).collect()
}

fn file_index(m: &Model, path: &str) -> usize {
    m.files
        .iter()
        .position(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
        .unwrap_or_else(|| panic!("no file {path:?}"))
}

fn reasons(m: &Model, path: &str) -> Vec<Reason> {
    let index = file_index(m, path);
    m.not_analyzed
        .iter()
        .filter(|n| n.file == index)
        .map(|n| n.reason)
        .collect()
}

/// How many hunks of the file have lines.
fn line_hunks(m: &Model, path: &str) -> usize {
    let index = file_index(m, path);
    m.hunks
        .iter()
        .filter(|h| h.file == index && h.old_len + h.new_len > 0)
        .count()
}

/// A repository whose base has `base` and whose head has `head`: `Some` writes a
/// file, `None` removes it.
fn scenario(base: &[(&str, &[u8])], head: &[(&str, Option<&[u8]>)]) -> Scenario {
    let mut repo = RepoBuilder::new();
    for (path, bytes) in base {
        repo.write(path, bytes);
    }
    let base = repo.commit("base");
    for (path, bytes) in head {
        match bytes {
            Some(bytes) => repo.write(path, bytes),
            None => repo.remove(path),
        }
    }
    let head = repo.commit("head");
    Scenario { repo, base, head }
}

/// (state, block kind, heading path, side, first line, line count) of a node.
type Shape<'a> = (DocState, BlockKind, Vec<&'a str>, SpanSide, usize, usize);

fn shape(n: &Node) -> Shape<'_> {
    let c = n.clause.as_ref().expect("a clause node has clause fields");
    (
        n.state,
        c.block_kind,
        c.heading_path.iter().map(String::as_str).collect(),
        c.span.side,
        c.span.start,
        c.span.len,
    )
}

fn sorted_shapes<'a>(nodes: &[&'a Node]) -> Vec<Shape<'a>> {
    let mut shapes: Vec<Shape<'a>> = nodes.iter().map(|n| shape(n)).collect();
    shapes.sort();
    shapes
}

// ---- the scenario of the plan ------------------------------------------------

#[test]
fn governance_clauses_has_sixteen_nodes_by_path_and_state() {
    let s = review_testkit::governance_clauses();
    let m = checked(&s, &Options::default());
    let mut counts: Vec<(&str, DocState, usize)> = Vec::new();
    for n in clauses(&m) {
        match counts
            .iter_mut()
            .find(|(p, st, _)| *p == n.path && *st == n.state)
        {
            Some(c) => c.2 += 1,
            None => counts.push((&n.path, n.state, 1)),
        }
    }
    counts.sort();
    let mut want = vec![
        // M3.2: a reworded paragraph is a pair, and a pair is `modified` on both
        // sides. The removed row, the added section and the files that are
        // deleted or added have no partner.
        ("AGENTS.md", DocState::Modified, 2),
        ("AGENTS.md", DocState::Removed, 1),
        ("AGENTS.md", DocState::Added, 2),
        ("docs/adr/0100-example.md", DocState::Modified, 2),
        ("docs/adr/0101-retired.md", DocState::Removed, 3),
        ("docs/adr/0102-added.md", DocState::Added, 4),
        ("docs/adr/0103-old-name.md", DocState::Modified, 1),
        ("docs/adr/0103-new-name.md", DocState::Modified, 1),
    ];
    want.sort();
    assert_eq!(counts, want);
    assert_eq!(clauses(&m).len(), 16);
    assert_eq!(in_clause(&m).len(), 16);
    // One pair for each of the three reworded paragraphs.
    assert_eq!(matches(&m).len(), 3);
}

#[test]
fn the_agents_file_has_a_node_for_each_changed_clause_and_none_for_an_unchanged_one() {
    let s = review_testkit::governance_clauses();
    let m = checked(&s, &Options::default());
    let got = sorted_shapes(&at(&m, "AGENTS.md"));
    let rules = vec!["Working rules"];
    let mut want: Vec<Shape> = vec![
        // The reworded paragraph, on both sides: a pair, so `modified` (M3.2).
        (
            DocState::Modified,
            BlockKind::Paragraph,
            rules.clone(),
            SpanSide::Old,
            2,
            1,
        ),
        (
            DocState::Modified,
            BlockKind::Paragraph,
            rules.clone(),
            SpanSide::New,
            2,
            1,
        ),
        // The removed table row, under two headings.
        (
            DocState::Removed,
            BlockKind::TableRow,
            vec!["Working rules", "Review"],
            SpanSide::Old,
            12,
            1,
        ),
        // The added section: its heading and its paragraph.
        (
            DocState::Added,
            BlockKind::Heading,
            rules,
            SpanSide::New,
            17,
            1,
        ),
        (
            DocState::Added,
            BlockKind::Paragraph,
            vec!["Working rules", "Releases"],
            SpanSide::New,
            19,
            1,
        ),
    ];
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn each_node_has_an_edge_from_a_hunk_whose_range_meets_its_span() {
    let s = review_testkit::governance_clauses();
    let m = checked(&s, &Options::default());
    assert_eq!(clauses(&m).len(), 16, "a floor: the loop below must run");
    for n in clauses(&m) {
        let c = n.clause.as_ref().expect("clause fields");
        let edges: Vec<&Edge> = in_clause(&m).into_iter().filter(|e| e.to == n.id).collect();
        assert!(!edges.is_empty(), "{}: no edge", n.path);
        for e in edges {
            let h = m
                .hunks
                .iter()
                .find(|h| h.id == e.from)
                .unwrap_or_else(|| panic!("{}: the edge starts at no hunk", n.path));
            assert_eq!(h.file, c.span.file, "{}", n.path);
            let (start, len) = match c.span.side {
                SpanSide::Old => (h.old_start, h.old_len),
                SpanSide::New => (h.new_start, h.new_len),
            };
            assert!(len > 0, "{}: a hunk with no lines on the side", n.path);
            assert!(
                c.span.start < start + len && start < c.span.start + c.span.len,
                "{}: span {:?} does not meet {start}+{len}",
                n.path,
                c.span
            );
            assert_eq!(e.provenance, Provenance::Deterministic);
            assert_eq!(e.evidence, vec![c.span], "{}", n.path);
            assert_eq!(e.evidence_total, 1);
            assert_eq!(e.scope, None);
        }
        // The path is the one of the side: the old path of a base clause.
        let f = &m.files[c.span.file];
        let path = match c.span.side {
            SpanSide::Old => f.old_path.as_deref(),
            SpanSide::New => f.new_path.as_deref(),
        };
        assert_eq!(Some(n.path.as_str()), path);
        // The state is the side's own unless the clause is an end of a pair, and
        // then it is `modified` (M3.2).
        let paired = matches(&m).iter().any(|e| e.from == n.id || e.to == n.id);
        let state = match (paired, c.span.side) {
            (true, _) => DocState::Modified,
            (false, SpanSide::Old) => DocState::Removed,
            (false, SpanSide::New) => DocState::Added,
        };
        assert_eq!(n.state, state, "{}", n.path);
        assert_eq!(c.side, c.span.side);
    }
}

#[test]
fn a_deleted_file_has_all_its_clauses_removed_and_an_added_file_all_added() {
    let s = review_testkit::governance_clauses();
    let m = checked(&s, &Options::default());
    let kinds = |path: &str| -> Vec<(BlockKind, Vec<Container>)> {
        let mut v: Vec<_> = at(&m, path)
            .iter()
            .map(|n| {
                let c = n.clause.as_ref().expect("fields");
                (c.block_kind, c.containers.clone())
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        kinds("docs/adr/0101-retired.md"),
        [
            (BlockKind::Heading, vec![]),
            (BlockKind::Paragraph, vec![]),
            (BlockKind::Paragraph, vec![]),
        ]
    );
    assert_eq!(
        kinds("docs/adr/0102-added.md"),
        [
            (BlockKind::Heading, vec![]),
            (BlockKind::Paragraph, vec![]),
            (BlockKind::Paragraph, vec![Container::ListItem]),
            (BlockKind::Paragraph, vec![Container::ListItem]),
        ]
    );
}

#[test]
fn a_renamed_file_has_the_old_path_on_the_base_clause_and_the_new_path_on_the_head_one() {
    let s = review_testkit::governance_clauses();
    let m = checked(&s, &Options::default());
    let old = at(&m, "docs/adr/0103-old-name.md");
    let new = at(&m, "docs/adr/0103-new-name.md");
    assert_eq!(old.len(), 1);
    assert_eq!(new.len(), 1);
    // The reworded paragraph is a pair across the rename (M3.2).
    assert_eq!(old[0].state, DocState::Modified);
    assert_eq!(new[0].state, DocState::Modified);
    // The same file, on its two sides.
    let (a, b) = (
        old[0].clause.as_ref().expect("fields"),
        new[0].clause.as_ref().expect("fields"),
    );
    assert_eq!(a.span.file, b.span.file);
    assert_eq!(m.files[a.span.file].status, "renamed");
    assert_eq!(a.heading_path, ["0103 Renamed note"]);
}

#[test]
fn the_node_fields_describe_the_clause() {
    let s = review_testkit::governance_clauses();
    let m = checked(&s, &Options::default());
    for n in clauses(&m) {
        let c = n.clause.as_ref().expect("fields");
        assert_eq!(n.id.len(), 64, "{}", n.id);
        assert!(
            n.id.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert_eq!(c.text_digest.len(), 64);
        assert!(
            c.text_digest
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert_eq!(c.heading_path.len(), c.heading_path_hex.len());
        assert!(c.heading_path.len() <= 6);
        // Short, plain headings: the hex is the text, and nothing was cut.
        for (text, hex) in c.heading_path.iter().zip(&c.heading_path_hex) {
            let bytes: Vec<u8> = (0..hex.len() / 2)
                .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex"))
                .collect();
            assert_eq!(text.as_bytes(), bytes.as_slice());
        }
        assert_eq!(c.heading_cut, None);
        assert!(c.byte_len > 0);
        assert!(!n.path_bytes_hex.is_empty());
    }
    // `heading_cut` is left out of the JSON when no heading was cut.
    let json = m.to_json();
    assert!(!json.contains("heading_cut"), "{json}");
    assert_eq!(json.matches("\"kind\": \"clause\"").count(), 16);
    assert_eq!(json.matches("\"kind\": \"in_clause\"").count(), 16);
}

#[test]
fn nodes_and_edges_are_sorted_and_the_clause_comes_after_the_test_node() {
    let s = review_testkit::governance_clauses();
    let m = checked(&s, &Options::default());
    assert_eq!(clauses(&m).len(), 16, "a floor: there are nodes to sort");
    let keys: Vec<(u8, &str)> = m
        .nodes
        .iter()
        .map(|n| {
            let rank = match n.kind {
                NodeKind::Doc => 0,
                NodeKind::ChangedSymbol => 1,
                NodeKind::AffectedSymbol => 2,
                NodeKind::Test => 3,
                NodeKind::Clause => 4,
            };
            (rank, n.id.as_str())
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    assert!(NodeKind::Clause > NodeKind::Test);
    assert_eq!(EdgeKind::InClause.rank(), 7);
    assert_eq!(EdgeKind::LikelyCovers.rank(), 6);
    let edges: Vec<(u8, &str, &str)> = m
        .edges
        .iter()
        .map(|e| (e.kind.rank(), e.from.as_str(), e.to.as_str()))
        .collect();
    let mut sorted = edges.clone();
    sorted.sort();
    assert_eq!(edges, sorted);
}

#[test]
fn a_clause_that_meets_two_hunks_is_one_node_with_two_edges() {
    let block = |a: &str, e: &str| {
        format!("# Notes\n\n```\n{a}\nline b\nline c\nline d\n{e}\n```\n\nAfter the block.\n")
    };
    let s = scenario(
        &[(
            "docs/adr/0500-block.md",
            block("line a", "line e").as_bytes(),
        )],
        &[(
            "docs/adr/0500-block.md",
            Some(block("line A", "line E").as_bytes()),
        )],
    );
    let m = checked(&s, &Options::default());
    assert_eq!(line_hunks(&m, "docs/adr/0500-block.md"), 2);
    let nodes = at(&m, "docs/adr/0500-block.md");
    assert_eq!(nodes.len(), 2, "the code block on each side");
    for n in &nodes {
        assert_eq!(
            n.clause.as_ref().expect("fields").block_kind,
            BlockKind::CodeBlock
        );
        let from: Vec<&str> = in_clause(&m)
            .into_iter()
            .filter(|e| e.to == n.id)
            .map(|e| e.from.as_str())
            .collect();
        assert_eq!(from.len(), 2, "one edge from each hunk");
        assert_ne!(from[0], from[1]);
    }
    assert_eq!(in_clause(&m).len(), 4);
}

// ---- the gate ------------------------------------------------------------------

#[test]
fn a_prose_markdown_file_and_a_governance_file_that_is_not_markdown_have_no_nodes() {
    let s = review_testkit::governance_clauses();
    let m = checked(&s, &Options::default());
    // The same edit in a governance Markdown file has nodes: the gate is the
    // only difference.
    assert!(!at(&m, "AGENTS.md").is_empty());
    for path in ["docs/guide.md", "docs/adr/0104-data.txt"] {
        assert!(at(&m, path).is_empty(), "{path}");
        assert_eq!(line_hunks(&m, path), 1, "{path} keeps its plain hunk");
        assert!(reasons(&m, path).is_empty(), "{path}");
    }
    // The edit of the prose file is the one of `AGENTS.md`, so the gate is the
    // only difference.
    let guide = file_index(&m, "docs/guide.md");
    let hunk = m.hunks.iter().find(|h| h.file == guide).expect("a hunk");
    assert_eq!(hunk.content_kind, ContentKind::Prose);
    let data = file_index(&m, "docs/adr/0104-data.txt");
    let hunk = m.hunks.iter().find(|h| h.file == data).expect("a hunk");
    assert_eq!(hunk.content_kind, ContentKind::Governance);
}

/// A note of 30 paragraphs, the eighth of them edited when `edited` is set.
fn thirty_paragraphs(edited: bool) -> Vec<u8> {
    let mut text = String::from("# Notes\n\n");
    for i in 0..30 {
        if edited && i == 7 {
            text.push_str("Paragraph 07 was edited in the rename.\n\n");
        } else {
            text.push_str(&format!("Paragraph {i:02} of the note, as it was.\n\n"));
        }
    }
    text.into_bytes()
}

/// F2 of the review of M3.1: the gate is the display path, the new path (the old
/// one for a deleted file), for both sides. A note renamed from `.txt` to `.md`
/// has clause nodes on both sides, the old one at its old path, and the model
/// passes `check_conservation`.
#[test]
fn a_file_renamed_from_txt_to_md_has_clauses_on_both_sides_and_passes_the_check() {
    let (old, new) = ("docs/adr/0200-x.txt", "docs/adr/0200-x.md");
    let s = scenario(
        &[(old, &thirty_paragraphs(false))],
        &[(old, None), (new, Some(&thirty_paragraphs(true)))],
    );
    let m = checked(&s, &Options::default());
    let file = &m.files[file_index(&m, new)];
    assert_eq!(file.status, "renamed");
    assert_eq!(file.old_path.as_deref(), Some(old));
    let (removed, added) = (at(&m, old), at(&m, new));
    assert_eq!(removed.len(), 1, "the edited paragraph, old side");
    assert_eq!(added.len(), 1, "the edited paragraph, new side");
    // The two sides of the edited paragraph are a pair (M3.2).
    assert_eq!(removed[0].state, DocState::Modified);
    assert_eq!(added[0].state, DocState::Modified);
    assert_eq!(matches(&m).len(), 1);
    assert!(reasons(&m, new).is_empty());
}

/// The other way: the display path is `.txt`, so neither side is read. The file
/// keeps its plain hunks and has no reason.
#[test]
fn a_file_renamed_from_md_to_txt_has_no_clause_and_passes_the_check() {
    let (old, new) = ("docs/adr/0200-x.md", "docs/adr/0200-x.txt");
    let s = scenario(
        &[(old, &thirty_paragraphs(false))],
        &[(old, None), (new, Some(&thirty_paragraphs(true)))],
    );
    let m = checked(&s, &Options::default());
    let file = &m.files[file_index(&m, new)];
    assert_eq!(file.status, "renamed");
    assert!(clauses(&m).is_empty());
    assert!(in_clause(&m).is_empty());
    assert_eq!(line_hunks(&m, new), 1, "the file keeps its plain hunk");
    assert!(reasons(&m, new).is_empty());
}

#[test]
fn the_extension_is_case_folded_and_only_md_and_markdown_count() {
    let text = |t: &str| format!("# Title\n\nFirst rule.\n\n{t}\n").into_bytes();
    let paths = [
        ("docs/adr/1000-upper.MD", true),
        ("docs/adr/1001-long.markdown", true),
        ("docs/adr/1002-mixed.MarkDown", true),
        ("docs/adr/1003-mdx.mdx", false),
        ("docs/adr/1004-nodot-md", false),
        ("docs/adr/1005-text.md.txt", false),
        ("docs/adr/1006-short.m", false),
    ];
    let base: Vec<(&str, Vec<u8>)> = paths.iter().map(|(p, _)| (*p, text("Old rule."))).collect();
    let head: Vec<(&str, Vec<u8>)> = paths.iter().map(|(p, _)| (*p, text("New rule."))).collect();
    let s = scenario(
        &base
            .iter()
            .map(|(p, b)| (*p, b.as_slice()))
            .collect::<Vec<_>>(),
        &head
            .iter()
            .map(|(p, b)| (*p, Some(b.as_slice())))
            .collect::<Vec<_>>(),
    );
    let m = checked(&s, &Options::default());
    for (path, nodes) in paths {
        assert_eq!(!at(&m, path).is_empty(), nodes, "{path}");
    }
}

/// I4: the rules come from the base. A `[[governs]]` doc of the base config is a
/// governance file, and one that only the head config names is not.
#[test]
fn a_governs_doc_of_the_base_config_is_read_and_one_of_the_head_config_is_not() {
    let doc = |t: &str| format!("# Title\n\n{t}\n").into_bytes();
    let base_config = b"version = 1\n[[governs]]\ndoc = \"notes/RULES.md\"\npaths = [\"src/**\"]\n";
    let head_config = b"version = 1\n[[governs]]\ndoc = \"notes/RULES.md\"\npaths = [\"src/**\"]\n[[governs]]\ndoc = \"notes/OTHER.md\"\npaths = [\"src/**\"]\n";
    let (old, new) = (doc("Old rule."), doc("New rule."));
    let s = scenario(
        &[
            (CONFIG_PATH, &base_config[..]),
            ("notes/RULES.md", &old[..]),
            ("notes/OTHER.md", &old[..]),
        ],
        &[
            (CONFIG_PATH, Some(&head_config[..])),
            ("notes/RULES.md", Some(&new[..])),
            ("notes/OTHER.md", Some(&new[..])),
        ],
    );
    let m = checked(&s, &Options::default());
    assert_eq!(at(&m, "notes/RULES.md").len(), 2);
    assert!(at(&m, "notes/OTHER.md").is_empty());
    assert_eq!(line_hunks(&m, "notes/OTHER.md"), 1);
}

// ---- line endings and a BOM ----------------------------------------------------

const LF: &str = "# Title\n\nFirst rule.\n\nSecond rule.\n";
const LF_EDIT: &str = "# Title\n\nFirst rule.\n\nSecond rule, reworded.\n";

fn one_file(path: &str, old: &[u8], new: &[u8]) -> Scenario {
    scenario(&[(path, old)], &[(path, Some(new))])
}

fn shapes_of(m: &Model, path: &str) -> Vec<(DocState, BlockKind, usize, usize)> {
    let mut v: Vec<_> = at(m, path)
        .iter()
        .map(|n| {
            let c = n.clause.as_ref().expect("fields");
            (n.state, c.block_kind, c.span.start, c.span.len)
        })
        .collect();
    v.sort();
    v
}

#[test]
fn a_crlf_file_gives_the_same_ids_and_lines_as_the_lf_file() {
    let path = "docs/adr/0600-line-ends.md";
    let lf = checked(
        &one_file(path, LF.as_bytes(), LF_EDIT.as_bytes()),
        &Options::default(),
    );
    let crlf = checked(
        &one_file(
            path,
            LF.replace('\n', "\r\n").as_bytes(),
            LF_EDIT.replace('\n', "\r\n").as_bytes(),
        ),
        &Options::default(),
    );
    assert_eq!(
        shapes_of(&lf, path),
        [
            // M3.2: the reworded paragraph is a pair, `modified` on both sides.
            (DocState::Modified, BlockKind::Paragraph, 4, 1),
            (DocState::Modified, BlockKind::Paragraph, 4, 1),
        ]
    );
    assert_eq!(shapes_of(&crlf, path), shapes_of(&lf, path));
    let ids = |m: &Model| -> Vec<String> {
        let mut v: Vec<String> = at(m, path).iter().map(|n| n.id.clone()).collect();
        v.sort();
        v
    };
    assert_eq!(ids(&crlf), ids(&lf), "the id ignores line endings");
    // The bytes differ: a CRLF file is longer.
    let starts = |m: &Model| -> Vec<usize> {
        let mut v: Vec<usize> = at(m, path)
            .iter()
            .map(|n| n.clause.as_ref().expect("fields").byte_start)
            .collect();
        v.sort();
        v
    };
    assert!(starts(&crlf).iter().zip(starts(&lf)).all(|(c, l)| *c > l));
}

#[test]
fn a_file_with_a_byte_order_mark_has_the_lines_of_the_file_without_it() {
    let path = "docs/adr/0601-bom.md";
    let bom = |t: &str| [&b"\xef\xbb\xbf"[..], t.as_bytes()].concat();
    let plain = checked(
        &one_file(path, LF.as_bytes(), LF_EDIT.as_bytes()),
        &Options::default(),
    );
    let marked = checked(
        &one_file(path, &bom(LF), &bom(LF_EDIT)),
        &Options::default(),
    );
    assert_eq!(shapes_of(&marked, path), shapes_of(&plain, path));
    // The two sides of the pair (the state is `modified` on both, M3.2).
    let start = |m: &Model, side: SpanSide| {
        at(m, path)
            .iter()
            .filter_map(|n| n.clause.as_ref())
            .find(|c| c.side == side)
            .map(|c| (c.byte_start, c.byte_len))
            .expect("a node")
    };
    for side in [SpanSide::New, SpanSide::Old] {
        let (p, m) = (start(&plain, side), start(&marked, side));
        assert_eq!(m.0, p.0 + 3, "the three bytes of the mark are counted");
        assert_eq!(m.1, p.1);
    }
}

/// A lone `\r` ends a line for the Markdown parser and not for the line diff. A
/// clause is placed by the diff's lines, so it meets the hunk the diff made: the
/// file below is one line to the diff, and every clause is on it.
#[test]
fn a_lone_cr_file_is_placed_by_the_lines_of_the_diff() {
    let path = "docs/adr/0602-lone-cr.md";
    let old = "# Title\r\rFirst rule.\r\rSecond rule.\r";
    let new = "# Title\r\rFirst rule.\r\rSecond rule, reworded.\r";
    let m = checked(
        &one_file(path, old.as_bytes(), new.as_bytes()),
        &Options::default(),
    );
    assert_eq!(line_hunks(&m, path), 1);
    let got = shapes_of(&m, path);
    assert_eq!(got.len(), 6, "{got:?}");
    assert!(
        got.iter()
            .all(|(_, _, start, len)| (*start, *len) == (0, 1)),
        "{got:?}"
    );
}

#[test]
fn a_non_utf8_markdown_file_has_no_nodes_and_keeps_its_note() {
    let path = "docs/adr/0603-bytes.md";
    let s = one_file(
        path,
        b"# Title\n\nRule \xff one.\n",
        b"# Title\n\nRule \xff two.\n",
    );
    let m = checked(&s, &Options::default());
    assert!(at(&m, path).is_empty());
    assert_eq!(reasons(&m, path), [Reason::NonUtf8]);
    // The same edit in UTF-8 text has nodes.
    let m = checked(
        &one_file(path, b"# Title\n\nRule one.\n", b"# Title\n\nRule two.\n"),
        &Options::default(),
    );
    assert_eq!(at(&m, path).len(), 2);
    assert_eq!(line_hunks(&m, path), 1);
}

// ---- the bounds ------------------------------------------------------------------

#[test]
fn each_bound_gives_the_file_its_reason_and_keeps_its_hunks() {
    let s = review_testkit::hostile_markdown();
    let m = checked(&s, &Options::default());
    assert!(clauses(&m).is_empty(), "no file has a node");
    assert!(in_clause(&m).is_empty());
    for (path, reason) in [
        // 512 KiB and one byte: over the side cap.
        ("docs/adr/0200-too-large.md", Reason::ParseBudgetExceeded),
        // The table the cancel stops.
        ("docs/adr/0201-table.md", Reason::ParseBudgetExceeded),
        // 20,001 paragraphs: one over the clause cap.
        ("docs/adr/0202-paragraphs.md", Reason::ClauseBudgetExceeded),
    ] {
        assert_eq!(reasons(&m, path), [reason], "{path}");
        assert!(line_hunks(&m, path) >= 1, "{path} keeps its plain hunks");
    }
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
}

#[test]
fn a_side_of_exactly_the_cap_is_parsed() {
    let path = "docs/adr/0700-cap.md";
    let head = review_testkit::one_long_paragraph(review_testkit::HOSTILE_MARKDOWN_SIDE_CAP);
    assert_eq!(head.len(), 512 * 1024);
    let s = one_file(path, b"A short rule.\n", head.as_bytes());
    let m = checked(&s, &Options::default());
    assert!(reasons(&m, path).is_empty());
    assert_eq!(at(&m, path).len(), 2, "the old and the new paragraph");
}

#[test]
fn a_bound_on_the_head_side_leaves_no_node_for_the_clean_base_side() {
    let path = "docs/adr/0701-head-trips.md";
    let s = one_file(
        path,
        b"# Title\n\nOne rule.\n",
        review_testkit::many_paragraphs(20_001).as_bytes(),
    );
    let m = checked(&s, &Options::default());
    assert!(at(&m, path).is_empty(), "the base clauses are not kept");
    assert_eq!(reasons(&m, path), [Reason::ClauseBudgetExceeded]);
}

// ---- the budget shared with tree-sitter (R56) ----------------------------------

const RS_OLD: &str = "fn alpha(x: u32) -> u32 {\n    x + 1\n}\n";
const RS_NEW: &str = "fn alpha(x: u32) -> u32 {\n    x + 2\n}\n";
const MD_OLD: &str = "# Title\n\nOne rule.\n";
const MD_NEW: &str = "# Title\n\nOne rule, reworded.\n";

fn budget(bytes: usize) -> Options {
    Options {
        max_total_parse_bytes: bytes as u64,
        ..Options::default()
    }
}

/// An added Rust file parses one side, so a budget of its length is spent when
/// it is done, whatever the lexer served: the length is charged first, and the
/// bytes served beyond it after the parse (R56). A Markdown file after it finds
/// either no byte left or the flag set.
fn rust_added_and_markdown_changed(rust: &str, md: &str) -> Scenario {
    scenario(
        &[(md, MD_OLD.as_bytes())],
        &[
            (rust, Some(RS_NEW.as_bytes())),
            (md, Some(MD_NEW.as_bytes())),
        ],
    )
}

#[test]
fn a_rust_file_that_spends_the_budget_gives_a_later_markdown_file_the_reason() {
    // `a/one.rs` comes before `docs/...` in the order of the paths.
    let (rust, md) = ("a/one.rs", "docs/adr/0800-late.md");
    let s = rust_added_and_markdown_changed(rust, md);
    let m = checked(&s, &budget(RS_NEW.len()));
    assert!(reasons(&m, rust).is_empty(), "the Rust side parses");
    assert_eq!(reasons(&m, md), [Reason::ParseBudgetExceeded]);
    assert!(at(&m, md).is_empty());
    assert_eq!(line_hunks(&m, md), 1, "the plain hunk stays");
    // With room, the same Markdown file has its nodes.
    let m = checked(&s, &budget(1 << 20));
    assert!(reasons(&m, md).is_empty());
    assert_eq!(at(&m, md).len(), 2);
}

#[test]
fn a_markdown_file_is_charged_the_length_of_each_side_and_a_later_rust_file_gets_the_reason() {
    // `docs/...` comes before `src/...`. The budget is exactly the two sides of
    // the Markdown file: it parses, and the Rust file after it finds none left.
    let (md, rust) = ("docs/adr/0801-early.md", "src/two.rs");
    let s = scenario(
        &[(rust, RS_OLD.as_bytes()), (md, MD_OLD.as_bytes())],
        &[
            (rust, Some(RS_NEW.as_bytes())),
            (md, Some(MD_NEW.as_bytes())),
        ],
    );
    let m = checked(&s, &budget(MD_OLD.len() + MD_NEW.len()));
    assert!(reasons(&m, md).is_empty());
    assert_eq!(at(&m, md).len(), 2, "the Markdown file fits exactly");
    assert_eq!(reasons(&m, rust), [Reason::ParseBudgetExceeded]);
    assert_eq!(line_hunks(&m, rust), 1);
    // One byte less and the new side does not fit: the Markdown file is refused,
    // and so is the Rust file after it.
    let m = checked(&s, &budget(MD_OLD.len() + MD_NEW.len() - 1));
    assert_eq!(reasons(&m, md), [Reason::ParseBudgetExceeded]);
    assert!(at(&m, md).is_empty());
    assert_eq!(reasons(&m, rust), [Reason::ParseBudgetExceeded]);
}

#[test]
fn a_spent_budget_refuses_every_later_markdown_file_even_a_small_one() {
    let big = format!("# Title\n\n{}\n", "word ".repeat(200));
    let s = scenario(
        &[
            ("docs/adr/0900-big.md", b"# Title\n\nOld.\n"),
            ("docs/adr/0901-small.md", b"# Title\n\nOne rule.\n"),
        ],
        &[
            ("docs/adr/0900-big.md", Some(big.as_bytes())),
            ("docs/adr/0901-small.md", Some(b"# Title\n\nNew.\n")),
        ],
    );
    // With room, both files have their nodes.
    let m = checked(&s, &Options::default());
    assert_eq!(clauses(&m).len(), 2 + 2);
    // The new side of the first file does not fit.
    let m = checked(&s, &budget(50));
    assert_eq!(
        reasons(&m, "docs/adr/0900-big.md"),
        [Reason::ParseBudgetExceeded]
    );
    assert_eq!(
        reasons(&m, "docs/adr/0901-small.md"),
        [Reason::ParseBudgetExceeded]
    );
    assert!(clauses(&m).is_empty());
}

#[test]
fn a_side_over_the_cap_costs_no_charge() {
    // The first file's new side is over the side cap and charges nothing, so the
    // second file still fits a budget of the sides that were charged.
    let (path_big, path_next) = ("docs/adr/0902-big.md", "docs/adr/0903-next.md");
    let big = review_testkit::one_long_paragraph(review_testkit::HOSTILE_MARKDOWN_SIDE_CAP + 1);
    let s = scenario(
        &[(path_big, b"A rule.\n"), (path_next, MD_OLD.as_bytes())],
        &[
            (path_big, Some(big.as_bytes())),
            (path_next, Some(MD_NEW.as_bytes())),
        ],
    );
    let m = checked(&s, &budget("A rule.\n".len() + MD_OLD.len() + MD_NEW.len()));
    assert_eq!(reasons(&m, path_big), [Reason::ParseBudgetExceeded]);
    assert!(reasons(&m, path_next).is_empty());
    assert_eq!(at(&m, path_next).len(), 2);
}

// ---- the output bound of the headings (M3.1, Task 50) ----

/// 19,990 short paragraphs under six headings of 256 control bytes each: the
/// worst the headings can write. A control byte is one source byte and four
/// escaped, and hex doubles the source, so a node repeats up to 9,216 bytes.
fn control_headings(paragraphs: usize) -> String {
    let control = "\u{1}".repeat(256);
    let mut s = String::new();
    for level in 1..=6 {
        s.push_str(&format!("{} {control}\n\n", "#".repeat(level)));
    }
    for i in 0..paragraphs {
        s.push_str(&format!("p{i}\n\n"));
    }
    s
}

/// What a node writes of its headings, in JSON bytes: a backslash and a quote
/// take two.
fn heading_json_bytes(n: &Node) -> usize {
    let f = n.clause.as_ref().expect("a clause has its fields");
    f.heading_path
        .iter()
        .chain(&f.heading_path_hex)
        .map(|s| s.len() + s.bytes().filter(|&b| b == b'\\' || b == b'"').count())
        .sum()
}

#[test]
fn clauses_under_six_headings_of_control_bytes_hit_the_byte_budget_and_the_model_checks() {
    let s = scenario(
        &[("AGENTS.md", b"# Rules\n")],
        &[("AGENTS.md", Some(control_headings(19_990).as_bytes()))],
    );
    let m = checked(&s, &Options::default());
    assert!(
        m.graph.incomplete.iter().any(|c| c == "clause_bytes"),
        "{:?}",
        m.graph.incomplete
    );
    assert!(!m.graph.incomplete.iter().any(|c| c == "clause_nodes"));
    let nodes = clauses(&m);
    assert!(
        (500..19_990).contains(&nodes.len()),
        "{} clause nodes",
        nodes.len()
    );
    let total: usize = nodes.iter().map(|n| heading_json_bytes(n)).sum();
    assert!(total <= 8 * 1024 * 1024, "{total} heading bytes");
    // The budget is the whole of it: the model is a little more than that.
    let json = m.to_json();
    assert!(
        json.len() < 10 * 1024 * 1024,
        "{} bytes of JSON",
        json.len()
    );
    // The nodes made are whole: each has its edge.
    assert_eq!(in_clause(&m).len(), nodes.len());
}

#[test]
fn the_same_headings_over_few_clauses_are_under_the_budget_and_complete() {
    let s = scenario(
        &[("AGENTS.md", b"# Rules\n")],
        &[("AGENTS.md", Some(control_headings(300).as_bytes()))],
    );
    let m = checked(&s, &Options::default());
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    // 6 headings and 300 paragraphs, and the removed `# Rules`.
    assert_eq!(clauses(&m).len(), 307);
    // A heading of 256 control bytes is whole: 1,024 escaped bytes, not cut.
    let deepest = clauses(&m)
        .into_iter()
        .filter_map(|n| n.clause.as_ref())
        .find(|f| f.heading_path.len() == 6)
        .expect("a clause under six headings");
    assert_eq!(deepest.heading_path[5].len(), 1024);
    assert_eq!(deepest.heading_cut, None);
}

#[test]
fn a_heading_over_256_source_bytes_is_cut_and_the_clause_says_so() {
    let long = "\u{1}".repeat(300);
    let text = format!("# {long}\n\nBody.\n");
    let s = scenario(
        &[("AGENTS.md", b"# Rules\n")],
        &[("AGENTS.md", Some(text.as_bytes()))],
    );
    let m = checked(&s, &Options::default());
    let body = clauses(&m)
        .into_iter()
        .filter_map(|n| n.clause.as_ref())
        .find(|f| f.block_kind == BlockKind::Paragraph)
        .expect("the paragraph");
    assert_eq!(body.heading_path[0].len(), 1024);
    assert_eq!(body.heading_path_hex[0].len(), 512);
    assert_eq!(body.heading_cut, Some(true));
}

/// A path of exactly the longest the engine takes (`MAX_PATH_BYTES`, 4,096):
/// 40 names of 100 bytes, one of 46 and `AGENTS.md`.
fn longest_governance_path() -> String {
    let mut path = String::new();
    for _ in 0..40 {
        path.push_str(&"x".repeat(100));
        path.push('/');
    }
    path.push_str(&"y".repeat(46));
    path.push('/');
    path.push_str("AGENTS.md");
    assert_eq!(path.len(), 4096);
    path
}

/// Every node repeats its path (4,096 bytes) and the hex of it (8,192): 12 KiB
/// for a node with no heading. They count to the same budget as the headings, so
/// the file below, with many clauses, gives `clause_bytes` and the JSON of its
/// nodes is the budget and a fixed part for each node: the other fields, at most
/// 1 KiB.
#[test]
fn clauses_in_a_file_with_the_longest_path_hit_the_byte_budget_and_the_model_checks() {
    use review_testkit::{TreeEnt, tree_scenario};
    let path = longest_governance_path();
    let head: String = (0..5_000).map(|i| format!("p{i}\n\n")).collect();
    let s = tree_scenario(
        &[(path.as_bytes(), TreeEnt::File(b"one\n"))],
        &[(path.as_bytes(), Some(TreeEnt::File(head.as_bytes())))],
    );
    let m = checked(&s, &Options::default());
    assert!(
        m.graph.incomplete.iter().any(|c| c == "clause_bytes"),
        "{:?}",
        m.graph.incomplete
    );
    let nodes = clauses(&m);
    // Each node costs 4,096 + 8,192 bytes and no heading: 682 fit in 8 MiB.
    assert_eq!(nodes.len(), 8 * 1024 * 1024 / (4096 + 8192));
    let json: usize = nodes
        .iter()
        .map(|n| serde_json::to_string(n).expect("a node is JSON").len())
        .sum();
    let budget = 8 * 1024 * 1024;
    assert!(
        json <= budget + 1024 * nodes.len(),
        "{json} bytes of JSON for {} nodes",
        nodes.len()
    );
    assert_eq!(in_clause(&m).len(), nodes.len());
}

/// A clause 100,000 quotes deep writes 100,000 names in its `containers`, 14
/// bytes each in JSON, about 1.4 MB for one node. The byte budget counts them:
/// eight such files (one clause each, 200 KB of text) would write 11 MB of
/// names, and the stage stops with `clause_bytes` before it.
#[test]
fn clauses_nested_100000_quotes_deep_hit_the_byte_budget_and_the_model_checks() {
    let deep = format!("{}text\n", "> ".repeat(100_000));
    let paths = [
        "AGENTS.md",
        "CLAUDE.md",
        "docs/adr/0501-a.md",
        "docs/adr/0502-b.md",
        "docs/adr/0503-c.md",
        "docs/adr/0504-d.md",
        "docs/adr/0505-e.md",
        "docs/adr/0506-f.md",
    ];
    let base: Vec<(&str, &[u8])> = paths.iter().map(|p| (*p, &b"# Rules\n"[..])).collect();
    let head: Vec<(&str, Option<&[u8]>)> =
        paths.iter().map(|p| (*p, Some(deep.as_bytes()))).collect();
    let s = scenario(&base, &head);
    let m = checked(&s, &Options::default());
    assert!(
        m.graph.incomplete.iter().any(|c| c == "clause_bytes"),
        "{:?}",
        m.graph.incomplete
    );
    let names: usize = clauses(&m)
        .iter()
        .filter_map(|n| n.clause.as_ref())
        .map(|f| serde_json::to_string(&f.containers).expect("json").len())
        .sum();
    assert!(names <= 8 * 1024 * 1024, "{names} bytes of container names");
    let deepest = clauses(&m)
        .iter()
        .filter_map(|n| n.clause.as_ref())
        .filter(|f| f.containers.len() == 100_000)
        .count();
    assert!((1..8).contains(&deepest), "{deepest} deep clauses");
    assert_eq!(in_clause(&m).len(), clauses(&m).len());
}
