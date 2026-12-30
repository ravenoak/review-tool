//! Cohorts (M1.6 Task 42, R88 to R90). Fixtures are synthetic, with invented
//! names. The verifier checks the cohorts from Task 43 (R92); the forged-model
//! tests for that are in `review-core/src/verify/graph_tests.rs`. Here a model
//! with cohorts passes `check`, and a list that is well formed but not the
//! engine's is caught by the recompute.

use std::collections::BTreeSet;
use std::time::Duration;

use review_core::model::graph::{DocState, Edge, EdgeKind, Node, NodeKind, Provenance, Scope};
use review_core::model::{Cohort, Model, cohort_id, cohorts_of};
use review_core::{Options, build_model, check_conservation};
use review_testkit::{Scenario, with_timeout};
use sha2::{Digest, Sha256};

use Provenance::{Approximate, Deterministic, Inferred};

// ---- helpers for the engine tests ----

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

/// The path of the file of a hunk.
fn path_of(m: &Model, hunk: &str) -> String {
    let h = m
        .hunks
        .iter()
        .find(|h| h.id == hunk)
        .unwrap_or_else(|| panic!("no hunk {hunk}"));
    let f = &m.files[h.file];
    f.new_path.clone().or(f.old_path.clone()).expect("a path")
}

/// The ids of the hunks of a file, in model order.
fn hunks_of(m: &Model, path: &str) -> Vec<String> {
    m.hunks
        .iter()
        .filter(|h| {
            let f = &m.files[h.file];
            f.new_path.as_deref() == Some(path) || f.old_path.as_deref() == Some(path)
        })
        .map(|h| h.id.clone())
        .collect()
}

/// The position in `cohorts` of the cohort that holds `hunk`.
fn position(m: &Model, hunk: &str) -> usize {
    let found: Vec<usize> = m
        .cohorts
        .iter()
        .enumerate()
        .filter(|(_, c)| c.hunks.iter().any(|h| h == hunk))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(found.len(), 1, "hunk {hunk} is in {found:?} cohorts");
    found[0]
}

/// Each cohort as the sorted paths of its hunks, as a set.
fn by_path(m: &Model) -> BTreeSet<Vec<String>> {
    m.cohorts
        .iter()
        .map(|c| {
            let mut v: Vec<String> = c.hunks.iter().map(|h| path_of(m, h)).collect();
            v.sort();
            v
        })
        .collect()
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

// ---- helpers for the pure stage ----

fn node(kind: NodeKind, id: &str) -> Node {
    Node {
        kind,
        id: id.to_owned(),
        path: String::new(),
        path_bytes_hex: String::new(),
        state: DocState::Modified,
        symbol: None,
        clause: None,
    }
}

fn changed(id: &str) -> Node {
    node(NodeKind::ChangedSymbol, id)
}

fn affected(id: &str) -> Node {
    node(NodeKind::AffectedSymbol, id)
}

fn edge(kind: EdgeKind, from: &str, to: &str, p: Provenance) -> Edge {
    let scope = (kind == EdgeKind::Governs).then_some(Scope::Directory);
    Edge::new(
        kind,
        from.to_owned(),
        to.to_owned(),
        p,
        Vec::new(),
        1,
        scope,
    )
    .unwrap_or_else(|| panic!("a {kind:?} edge {from} to {to} ({p:?}) must build"))
}

fn defines(hunk: &str, sym: &str) -> Edge {
    edge(EdgeKind::Defines, hunk, sym, Deterministic)
}

fn uses(user: &str, used: &str, p: Provenance) -> Edge {
    edge(EdgeKind::Uses, user, used, p)
}

/// The member lists of the cohorts, in order.
fn members(c: &[Cohort]) -> Vec<Vec<String>> {
    c.iter().map(|c| c.hunks.clone()).collect()
}

fn run(hunks: &[&str], nodes: &[Node], edges: &[Edge]) -> Vec<Vec<String>> {
    members(&cohorts_of(hunks, nodes, edges))
}

fn lists(v: &[&[&str]]) -> Vec<Vec<String>> {
    v.iter().map(|l| strs(l)).collect()
}

/// A small deterministic generator (splitmix64), so no crate is needed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

// ---- the registries (the fixture) ----

#[test]
fn the_m1_6_fixtures_are_in_the_registries() {
    let name = "cohorts";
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

#[test]
fn the_m1_6_fixtures_model_and_pass_check() {
    let m = checked(&review_testkit::cohorts());
    assert_eq!(m.files.len(), 12);
    assert_eq!(m.hunks.len(), 13);
    assert_eq!(m.config.error, None);
    assert!(m.graph.incomplete.is_empty());
    assert!(!m.cohorts.is_empty(), "no cohort");
}

// ---- R88 and R89 on the engine ----

#[test]
fn every_hunk_is_in_exactly_one_cohort() {
    let mut not_analyzed = 0;
    let mut zero_line = 0;
    let mut seen = 0;
    for (name, s) in review_testkit::openable_scenarios() {
        // No merge base: a usage error, not a model.
        if name == "unrelated" {
            continue;
        }
        let m = model_of(&s);
        let mut all: Vec<&str> = m
            .cohorts
            .iter()
            .flat_map(|c| c.hunks.iter().map(String::as_str))
            .collect();
        all.sort_unstable();
        let mut want: Vec<&str> = m.hunks.iter().map(|h| h.id.as_str()).collect();
        want.sort_unstable();
        assert_eq!(all, want, "{name}: the cohorts do not hold each hunk once");
        assert!(m.cohorts.len() <= m.hunks.len(), "{name}");
        assert!(m.cohorts.iter().all(|c| !c.hunks.is_empty()), "{name}");
        not_analyzed += m.not_analyzed.len();
        zero_line += m
            .hunks
            .iter()
            .filter(|h| (h.old_len, h.new_len) == (0, 0))
            .count();
        seen += 1;
    }
    assert!(seen >= 30, "only {seen} scenarios checked");
    // The loop met the hard cases: files that are not analyzed and hunks with no
    // lines.
    assert!(not_analyzed >= 5, "{not_analyzed} files not analyzed");
    assert!(zero_line >= 5, "{zero_line} zero-line hunks");
}

#[test]
fn a_file_that_is_not_analyzed_has_its_hunk_in_a_cohort() {
    for s in [
        review_testkit::binary_modified(),
        review_testkit::rename_pure(),
    ] {
        let m = checked(&s);
        assert!(!m.not_analyzed.is_empty() || m.hunks.iter().any(|h| h.new_len == 0));
        for h in &m.hunks {
            let _ = position(&m, &h.id);
        }
        assert_eq!(m.cohorts.len(), m.hunks.len(), "no relation joins them");
    }
}

#[test]
fn the_cohorts_fixture_has_the_cohorts_its_comment_says() {
    let m = checked(&review_testkit::cohorts());
    let want: BTreeSet<Vec<String>> = [
        strs(&["src/ledger.rs", "src/ledger.rs"]),
        strs(&[
            "src/sites/s0.rs",
            "src/sites/s1.rs",
            "src/sites/s2.rs",
            "src/sites/s3.rs",
        ]),
        strs(&["src/money.rs"]),
        strs(&["src/stamp.rs"]),
        strs(&["src/ping.rs", "src/pong.rs"]),
        strs(&["src/probe.rs"]),
        strs(&["src/unit.rs"]),
        strs(&["notes/plan.txt"]),
    ]
    .into_iter()
    .collect();
    assert_eq!(by_path(&m), want);
    assert_eq!(m.cohorts.len(), 8);
}

#[test]
fn two_hunks_of_one_symbol_share_a_cohort() {
    let m = checked(&review_testkit::cohorts());
    let ids = hunks_of(&m, "src/ledger.rs");
    assert_eq!(ids.len(), 2);
    let at = position(&m, &ids[0]);
    assert_eq!(position(&m, &ids[1]), at);
    let mut want = ids.clone();
    want.sort();
    assert_eq!(m.cohorts[at].hunks, want);
}

#[test]
fn a_same_edit_group_is_one_cohort() {
    let m = checked(&review_testkit::cohorts());
    let mut group: Vec<String> = (0..4)
        .flat_map(|n| hunks_of(&m, &format!("src/sites/s{n}.rs")))
        .collect();
    assert_eq!(group.len(), 4);
    group.sort();
    let at = position(&m, &group[0]);
    assert_eq!(m.cohorts[at].hunks, group);
}

#[test]
fn a_deviant_joins_its_group() {
    let m = checked(&review_testkit::mechanical_group_with_deviant());
    let deviates: Vec<&Edge> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::DeviatesFrom)
        .collect();
    assert!(!deviates.is_empty(), "the fixture has a deviant");
    for e in deviates {
        assert_eq!(position(&m, &e.from), position(&m, &e.to), "{e:?}");
    }
    // The group of twelve and the deviant are one cohort: calls/c13.rs is in it.
    let group = position(&m, &hunks_of(&m, "calls/c00.rs")[0]);
    assert!(
        m.cohorts[group]
            .hunks
            .contains(&hunks_of(&m, "calls/c13.rs")[0])
    );
}

#[test]
fn a_moved_pair_is_one_cohort() {
    let m = checked(&review_testkit::moved_items());
    let moved: Vec<&Edge> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::MovedFrom)
        .collect();
    assert!(moved.len() >= 3, "{} moved_from edges", moved.len());
    for e in moved {
        assert_eq!(position(&m, &e.from), position(&m, &e.to), "{e:?}");
    }
}

#[test]
fn a_use_orders_the_defining_cohort_first() {
    let m = checked(&review_testkit::cohorts());
    let money = hunks_of(&m, "src/money.rs")[0].clone();
    let stamp = hunks_of(&m, "src/stamp.rs")[0].clone();
    // The fixture picked the text so that the user's hunk has the smaller id:
    // an order by id alone would put it first.
    assert!(stamp < money, "the fixture lost its point");
    assert!(position(&m, &money) < position(&m, &stamp));
    assert!(
        m.edges.iter().any(|e| e.kind == EdgeKind::Uses
            && e.provenance == Approximate
            && m.nodes.iter().any(|n| n.id == e.from
                && n.kind == NodeKind::ChangedSymbol
                && n.symbol.as_ref().is_some_and(|s| s.name == "stamp_label"))),
        "the fixture has the use"
    );
}

#[test]
fn an_inferred_use_does_not_order_or_join_on_the_engine() {
    let m = checked(&review_testkit::cohorts());
    let probe = hunks_of(&m, "src/probe.rs")[0].clone();
    let unit = hunks_of(&m, "src/unit.rs")[0].clone();
    assert!(
        m.edges
            .iter()
            .any(|e| e.kind == EdgeKind::Uses && e.provenance == Inferred),
        "the fixture has an inferred use"
    );
    assert_ne!(position(&m, &probe), position(&m, &unit));
    // With no order between them, the smaller id goes first.
    assert_eq!(probe < unit, position(&m, &probe) < position(&m, &unit));
}

#[test]
fn a_cycle_of_two_changed_symbols_is_one_cohort() {
    let m = checked(&review_testkit::cohorts());
    let ping = hunks_of(&m, "src/ping.rs")[0].clone();
    let pong = hunks_of(&m, "src/pong.rs")[0].clone();
    let at = position(&m, &ping);
    assert_eq!(position(&m, &pong), at);
    assert_eq!(m.cohorts[at].hunks.len(), 2);
    // And the same by hand: two symbols that use each other.
    let nodes = [changed("s1"), changed("s2")];
    let edges = [
        defines("a", "s1"),
        defines("b", "s2"),
        uses("s1", "s2", Approximate),
        uses("s2", "s1", Approximate),
    ];
    assert_eq!(
        run(&["a", "b", "c"], &nodes, &edges),
        lists(&[&["a", "b"], &["c"]])
    );
}

#[test]
fn a_use_by_an_affected_symbol_adds_no_order_on_the_engine() {
    let m = checked(&review_testkit::cohorts());
    // `report_line` is unchanged and calls `format_cents`.
    let report = m
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::AffectedSymbol)
        .expect("an affected symbol");
    assert!(
        m.edges
            .iter()
            .any(|e| e.kind == EdgeKind::Uses && e.from == report.id),
        "the fixture has the use"
    );
    // Each cohort holds what the comment of the fixture says, so no order or
    // join came from the affected caller.
    assert_eq!(m.cohorts.len(), 8);
}

#[test]
fn a_hunk_with_no_relation_is_a_cohort_of_one() {
    let m = checked(&review_testkit::cohorts());
    let plan = hunks_of(&m, "notes/plan.txt");
    assert_eq!(plan.len(), 1);
    assert_eq!(m.cohorts[position(&m, &plan[0])].hunks, plan);
    assert_eq!(run(&["x", "y"], &[], &[]), lists(&[&["x"], &["y"]]));
}

// ---- R88 and R89 on the pure stage ----

#[test]
fn a_use_orders_the_defining_cohort_first_by_hand() {
    // `a` is the user and has the smaller id. `b` defines what it uses, so `b`
    // comes first. An order by id would say `a`, `b`.
    let nodes = [changed("sa"), changed("sb")];
    let defs = [defines("a", "sa"), defines("b", "sb")];
    let mut edges = defs.to_vec();
    edges.push(uses("sa", "sb", Approximate));
    assert_eq!(run(&["a", "b"], &nodes, &edges), lists(&[&["b"], &["a"]]));
    // The other way round: the user is `b`, so `a` is first, by both rules.
    let mut edges = defs.to_vec();
    edges.push(uses("sb", "sa", Approximate));
    assert_eq!(run(&["a", "b"], &nodes, &edges), lists(&[&["a"], &["b"]]));
    // Three in a row, against the ids: c uses b uses a, but the ids run a, b, c
    // and the users are the smaller ones.
    let nodes = [changed("s1"), changed("s2"), changed("s3")];
    let edges = [
        defines("a", "s1"),
        defines("b", "s2"),
        defines("c", "s3"),
        uses("s1", "s2", Approximate),
        uses("s2", "s3", Approximate),
    ];
    assert_eq!(
        run(&["a", "b", "c"], &nodes, &edges),
        lists(&[&["c"], &["b"], &["a"]])
    );
}

#[test]
fn an_inferred_use_does_not_order() {
    let nodes = [changed("sa"), changed("sb")];
    let edges = [
        defines("a", "sa"),
        defines("b", "sb"),
        uses("sa", "sb", Inferred),
    ];
    // No order: the smaller id first, and no join.
    assert_eq!(run(&["a", "b"], &nodes, &edges), lists(&[&["a"], &["b"]]));
}

#[test]
fn a_use_never_joins() {
    let nodes = [changed("sa"), changed("sb")];
    let edges = [
        defines("a", "sa"),
        defines("b", "sb"),
        uses("sa", "sb", Approximate),
    ];
    assert_eq!(run(&["a", "b"], &nodes, &edges).len(), 2);
}

#[test]
fn a_use_by_an_affected_symbol_adds_no_order() {
    // An affected symbol that, against the engine's rule, also has a `defines`
    // edge. Only a `changed_symbol` node on both ends gives an order edge.
    let nodes = [affected("x"), changed("sb")];
    let edges = [
        defines("a", "x"),
        defines("b", "sb"),
        uses("x", "sb", Approximate),
    ];
    assert_eq!(run(&["a", "b"], &nodes, &edges), lists(&[&["a"], &["b"]]));
    // An affected symbol is never joined by a `defines` edge either.
    let edges = [
        defines("a", "x"),
        defines("b", "x"),
        uses("x", "sb", Approximate),
    ];
    assert_eq!(run(&["a", "b"], &nodes, &edges), lists(&[&["a"], &["b"]]));
}

#[test]
fn defines_joins_every_hunk_of_a_symbol_and_a_hunk_of_two_symbols_joins_both() {
    let nodes = [changed("s1"), changed("s2")];
    let edges = [
        defines("a", "s1"),
        defines("c", "s1"),
        defines("e", "s1"),
        defines("c", "s2"),
        defines("d", "s2"),
    ];
    assert_eq!(
        run(&["a", "b", "c", "d", "e"], &nodes, &edges),
        lists(&[&["a", "c", "d", "e"], &["b"]])
    );
}

#[test]
fn the_three_hunk_relations_join_and_a_deviant_is_one_of_them() {
    for kind in [
        EdgeKind::MovedFrom,
        EdgeKind::SameEditAs,
        EdgeKind::DeviatesFrom,
    ] {
        let edges = [edge(kind, "c", "a", Deterministic)];
        assert_eq!(
            run(&["a", "b", "c"], &[], &edges),
            lists(&[&["a", "c"], &["b"]]),
            "{kind:?}"
        );
    }
    // An approximate deviant joins as well.
    let edges = [edge(EdgeKind::DeviatesFrom, "b", "a", Approximate)];
    assert_eq!(
        run(&["a", "b", "c"], &[], &edges),
        lists(&[&["a", "b"], &["c"]])
    );
}

#[test]
fn governs_and_likely_covers_do_not_join() {
    let nodes = [
        node(NodeKind::Doc, "doc"),
        node(NodeKind::Test, "test"),
        changed("s1"),
    ];
    let edges = [
        edge(EdgeKind::Governs, "doc", "a", Deterministic),
        edge(EdgeKind::Governs, "doc", "c", Deterministic),
        edge(EdgeKind::LikelyCovers, "test", "a", Approximate),
        edge(EdgeKind::LikelyCovers, "test", "b", Inferred),
    ];
    assert_eq!(
        run(&["a", "b", "c"], &nodes, &edges),
        lists(&[&["a"], &["b"], &["c"]])
    );
}

#[test]
fn a_changed_symbol_with_no_defines_edge_is_skipped() {
    // `s2` has a node and no `defines` edge (a cap cut it), and so has no
    // cohort: an order edge that names it is skipped, not an error.
    let nodes = [changed("s1"), changed("s2")];
    let edges = [
        defines("b", "s1"),
        uses("s1", "s2", Approximate),
        uses("s2", "s1", Approximate),
    ];
    assert_eq!(run(&["a", "b"], &nodes, &edges), lists(&[&["a"], &["b"]]));
}

#[test]
fn an_edge_to_a_missing_node_is_ignored() {
    let nodes = [changed("s1")];
    let edges = [
        // A hunk to a symbol that has no node.
        defines("a", "ghost"),
        // A symbol that has no node, to a hunk.
        defines("ghost", "s1"),
        // Hunk relations with an end that is no hunk.
        edge(EdgeKind::MovedFrom, "a", "nowhere", Deterministic),
        edge(EdgeKind::SameEditAs, "nowhere", "b", Deterministic),
        edge(EdgeKind::DeviatesFrom, "s1", "b", Deterministic),
        // Uses between nodes that do not exist, and one that does.
        uses("ghost", "phantom", Approximate),
        uses("s1", "phantom", Approximate),
        uses("phantom", "s1", Inferred),
        defines("b", "s1"),
    ];
    assert_eq!(
        run(&["a", "b", "c"], &nodes, &edges),
        lists(&[&["a"], &["b"], &["c"]])
    );
    assert_eq!(run(&[], &nodes, &edges), Vec::<Vec<String>>::new());
}

#[test]
fn the_members_are_sorted_ascending() {
    // The hunk ids come in any order, and the lists are ascending by bytes.
    let edges = [
        edge(EdgeKind::SameEditAs, "z", "m", Deterministic),
        edge(EdgeKind::SameEditAs, "a", "m", Deterministic),
    ];
    let out = run(&["z", "m", "a", "q"], &[], &edges);
    assert_eq!(out, lists(&[&["a", "m", "z"], &["q"]]));
    // Bytes, not characters: "B" (0x42) sorts before "a" (0x61).
    let edges = [edge(EdgeKind::SameEditAs, "a", "B", Deterministic)];
    assert_eq!(run(&["a", "B"], &[], &edges), lists(&[&["B", "a"]]));
}

#[test]
fn a_repeated_hunk_id_is_one_hunk() {
    assert_eq!(run(&["a", "a", "b"], &[], &[]), lists(&[&["a"], &["b"]]));
}

#[test]
fn an_approximate_defines_joins_like_a_deterministic_one() {
    // R88: provenance does not matter for the join. A header or decoration
    // `defines` is `approximate`, and it joins the hunks of its symbol.
    let out = run(
        &["a", "b"],
        &[changed("s")],
        &[
            defines("a", "s"),
            edge(EdgeKind::Defines, "b", "s", Approximate),
        ],
    );
    assert_eq!(out, lists(&[&["a", "b"]]));
}

// ---- R90: the id ----

/// The id by the rule of R90, written out again.
fn reference_id(ids: &[&str]) -> String {
    let mut sha = Sha256::new();
    for part in std::iter::once("coh1").chain(ids.iter().copied()) {
        sha.update((part.len() as u64).to_le_bytes());
        sha.update(part.as_bytes());
    }
    sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn the_id_is_a_framed_hash() {
    assert_eq!(
        cohort_id(&["aa", "bb"]),
        "a09fc337c3f269690fa48544d2c589c67bdeb58f447b34aa53dd5bf733821ca2"
    );
    for ids in [&["aa", "bb"][..], &["a"], &["a", "bc"], &[], &["a", ""]] {
        assert_eq!(cohort_id(ids), reference_id(ids), "{ids:?}");
    }
    // The same bytes, split differently: a separator-free hash would agree.
    assert_ne!(cohort_id(&["a", "bc"]), cohort_id(&["ab", "c"]));
    assert_eq!(
        cohort_id(&["a", "bc"]),
        "96c2f9b29df82effa598f274e3c96149a54bc6fc904d8ebbb4f9935c2157cbe3"
    );
    // 64 lowercase hex digits.
    let id = cohort_id(&["x"]);
    assert_eq!(id.len(), 64);
    assert!(
        id.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
}

#[test]
fn the_stage_gives_each_cohort_the_id_of_its_members() {
    let edges = [edge(EdgeKind::SameEditAs, "b", "a", Deterministic)];
    let out = cohorts_of(&["a", "b", "c"], &[], &edges);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].id, reference_id(&["a", "b"]));
    assert_eq!(out[1].id, reference_id(&["c"]));
}

#[test]
fn the_id_is_stable_when_the_cohort_moves() {
    // `m` and `n` are one cohort. It is first when they are the only hunks, and
    // third when two hunks with smaller ids come before it.
    let edges = [edge(EdgeKind::SameEditAs, "n", "m", Deterministic)];
    let alone = cohorts_of(&["m", "n"], &[], &edges);
    let later = cohorts_of(&["a", "b", "m", "n"], &[], &edges);
    assert_eq!(alone[0].hunks, strs(&["m", "n"]));
    assert_eq!(later[2].hunks, strs(&["m", "n"]));
    assert_eq!(alone[0].id, later[2].id);
    // A member that joins or leaves changes it.
    let more = cohorts_of(
        &["m", "n", "o"],
        &[],
        &[
            edges[0].clone(),
            edge(EdgeKind::SameEditAs, "o", "m", Deterministic),
        ],
    );
    assert_ne!(more[0].id, alone[0].id);
}

// ---- determinism ----

/// A graph of 40 hunks and 25 symbols with joins, uses of each provenance and a
/// few cycles.
fn random_graph(rng: &mut Rng) -> (Vec<String>, Vec<Node>, Vec<Edge>) {
    let hunks: Vec<String> = (0..40).map(|i| format!("h{i:02}")).collect();
    let syms: Vec<String> = (0..25).map(|i| format!("s{i:02}")).collect();
    let mut nodes: Vec<Node> = syms.iter().map(|s| changed(s)).collect();
    nodes.push(affected("af"));
    nodes.push(node(NodeKind::Doc, "doc"));
    let mut edges = Vec::new();
    for s in &syms {
        for _ in 0..1 + rng.below(2) {
            edges.push(defines(&hunks[rng.below(40)], s));
        }
    }
    for _ in 0..8 {
        let (a, b) = (rng.below(40), rng.below(40));
        if a != b {
            edges.push(edge(
                [EdgeKind::MovedFrom, EdgeKind::SameEditAs][rng.below(2)],
                &hunks[a],
                &hunks[b],
                Deterministic,
            ));
        }
    }
    for _ in 0..40 {
        let (a, b) = (rng.below(25), rng.below(25));
        if a != b {
            let p = [Approximate, Inferred][rng.below(2)];
            edges.push(uses(&syms[a], &syms[b], p));
        }
    }
    edges.push(uses("af", &syms[0], Approximate));
    edges.push(edge(EdgeKind::Governs, "doc", &hunks[0], Deterministic));
    edges.push(edge(EdgeKind::Governs, "doc", &hunks[1], Deterministic));
    (hunks, nodes, edges)
}

#[test]
fn output_does_not_depend_on_the_order_of_edges() {
    let mut rng = Rng(7);
    let mut sizes = BTreeSet::new();
    for case in 0..60 {
        let (hunks, nodes, edges) = random_graph(&mut rng);
        let ids: Vec<&str> = hunks.iter().map(String::as_str).collect();
        let first = cohorts_of(&ids, &nodes, &edges);
        sizes.insert(first.len());
        // Every hunk once.
        assert_eq!(first.iter().map(|c| c.hunks.len()).sum::<usize>(), 40);
        for round in 0..6 {
            let (mut e, mut n, mut h) = (edges.clone(), nodes.clone(), ids.clone());
            rng.shuffle(&mut e);
            rng.shuffle(&mut n);
            rng.shuffle(&mut h);
            let again = cohorts_of(&h, &n, &e);
            assert_eq!(again, first, "case {case} round {round}");
        }
    }
    // The graphs are not all trivial.
    assert!(sizes.len() > 3, "{sizes:?}");
}

#[test]
fn a_model_with_cohorts_passes_check() {
    // `check` reads the cohorts (`graph_cohort`, R92), and it rebuilds the model,
    // so the cohorts are rebuilt and compared whole.
    let m = checked(&review_testkit::cohorts());
    assert!(!m.cohorts.is_empty());
    for (name, s) in [
        ("moved_items", review_testkit::moved_items()),
        ("symbols", review_testkit::symbols()),
        ("uses", review_testkit::uses()),
        ("test_links", review_testkit::test_links()),
    ] {
        let m = checked(&s);
        assert!(!m.cohorts.is_empty(), "{name}");
    }
}

#[test]
fn the_recompute_names_a_changed_cohort_list() {
    // A reversed list is well formed for `graph_cohort` (it does not read the
    // order), so the recompute catches it, and says which part.
    let s = review_testkit::cohorts();
    let mut m = model_of(&s);
    assert!(m.cohorts.len() > 1, "the fixture has cohorts");
    m.cohorts.reverse();
    let err = check_conservation(s.repo.path(), &m, &Options::default())
        .expect_err("a reordered list is refused");
    let text = err.to_string();
    assert!(text.contains("recompute (cohorts)"), "{text}");
}

#[test]
fn json_has_cohorts_after_hunks_and_before_nodes() {
    let m = model_of(&review_testkit::cohorts());
    let json = m.to_json();
    let at = |key: &str| json.find(&format!("\n  \"{key}\": ")).expect(key);
    assert!(at("hunks") < at("cohorts") && at("cohorts") < at("nodes"));
    let c = &m.cohorts[0];
    let one = serde_json::to_string(c).expect("json");
    assert!(
        one.starts_with(&format!("{{\"id\":\"{}\",\"hunks\":[", c.id)),
        "{one}"
    );
}

// ---- bounds ----

#[test]
fn a_chain_of_5000_changed_functions_runs_on_a_2_mib_thread() {
    // Symbol i uses symbol i + 1, so the order is h4999 first and h0000 last:
    // the reverse of the ids. This is an end to end check of the order, not a
    // stack guard: a recursive Tarjan passes it. The 100,000-node test of
    // `a_path_and_a_cycle_of_100000_run_on_a_2_mib_thread` in `model/cohorts.rs` is the stack guard.
    const N: usize = 5000;
    let out = with_timeout(Duration::from_secs(120), "a chain of 5000 cohorts", || {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(|| {
                let hunks: Vec<String> = (0..N).map(|i| format!("h{i:05}")).collect();
                let syms: Vec<String> = (0..N).map(|i| format!("s{i:05}")).collect();
                let mut nodes: Vec<Node> = syms.iter().map(|s| changed(s)).collect();
                nodes.push(node(NodeKind::Doc, "doc"));
                let mut edges: Vec<Edge> = Vec::new();
                for i in 0..N {
                    edges.push(defines(&hunks[i], &syms[i]));
                    if i + 1 < N {
                        edges.push(uses(&syms[i], &syms[i + 1], Approximate));
                    }
                }
                let ids: Vec<&str> = hunks.iter().map(String::as_str).collect();
                let out = cohorts_of(&ids, &nodes, &edges);
                out.into_iter().map(|c| c.hunks).collect::<Vec<_>>()
            })
            .expect("spawn")
            .join()
            .expect("the stage overflowed or panicked")
    });
    assert_eq!(out.len(), N);
    for (k, list) in out.iter().enumerate() {
        assert_eq!(list, &vec![format!("h{:05}", N - 1 - k)], "place {k}");
    }
}
