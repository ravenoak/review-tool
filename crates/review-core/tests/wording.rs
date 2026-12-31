//! The wording of clause nodes in the model (M3.3, Task 57): the modal words of
//! each clause and, for a clause that changed, the classes of the change. The
//! tests of the caps and of the step counter, which need crate-private seams,
//! are unit tests in `src/model/clause_stage.rs`.
//!
//! Every fixture is synthetic, with invented names. The expectations are worked
//! out by hand from the lexicon table (`docs/lexicon.md`): `must` is mandatory
//! at 600, `should` recommended at 500, `MUST` and `MUST NOT` mandatory at
//! 1000, `shall` at 900, `do not` at 800.

use review_core::model::graph::{
    BlockKind, DocState, EdgeKind, Node, NodeKind, SpanSide, WordingClass as C, WordingRule as R,
};
use review_core::model::{Model, SCHEMA_VERSION};
use review_core::{Options, build_model, check_conservation};
use review_testkit::{RepoBuilder, Scenario};

fn build(s: &Scenario) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .unwrap_or_else(|e| panic!("build_model: {e}"))
}

/// The model of `s`, which `check_conservation` accepts: the verifier and the
/// recompute agree with the stage.
fn checked(s: &Scenario) -> Model {
    let m = build(s);
    check_conservation(s.repo.path(), &m, &Options::default())
        .unwrap_or_else(|e| panic!("check: {e}"));
    m
}

fn clause_nodes(m: &Model) -> Vec<&Node> {
    m.nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Clause)
        .collect()
}

/// A modal word the test expects: the word as the file spells it, the id of its
/// lexicon entry and its confidence.
type Modal = (&'static str, &'static str, u16);
/// A signal the test expects: the rule, the side and the bytes it points at.
type Signal = (R, SpanSide, &'static str);

/// What one node of the model must hold.
struct Want {
    path: &'static str,
    side: SpanSide,
    kind: BlockKind,
    state: DocState,
    /// `None`: the node has no `wording` key.
    wording: Option<Words>,
}

#[derive(Default)]
struct Words {
    classes: &'static [C],
    rules: &'static [R],
    confidence_milli: Option<u16>,
    modals: &'static [Modal],
    signals: &'static [Signal],
}

fn plain(path: &'static str, side: SpanSide, kind: BlockKind, state: DocState) -> Want {
    Want {
        path,
        side,
        kind,
        state,
        wording: None,
    }
}

/// A node that holds its modal words and no class.
fn modals_only(
    path: &'static str,
    side: SpanSide,
    kind: BlockKind,
    state: DocState,
    modals: &'static [Modal],
) -> Want {
    Want {
        path,
        side,
        kind,
        state,
        wording: Some(Words {
            modals,
            ..Words::default()
        }),
    }
}

const OLD: SpanSide = SpanSide::Old;
const NEW: SpanSide = SpanSide::New;
const MOD: DocState = DocState::Modified;
const PARA: BlockKind = BlockKind::Paragraph;

/// The text of a file on a side, from the table of the scenario.
fn text_of(path: &str, side: SpanSide) -> &'static str {
    let files = review_testkit::wording_changes_files();
    let (_, base, head) = files
        .into_iter()
        .find(|(p, _, _)| *p == path)
        .unwrap_or_else(|| panic!("no file {path}"));
    match side {
        OLD => base,
        NEW => head,
    }
    .unwrap_or_else(|| panic!("{path} has no {side:?} side"))
}

/// The bytes of the clause of a node, in the file on its side.
fn clause_text(n: &Node, text: &'static str) -> &'static str {
    let f = n.clause.as_ref().expect("clause fields");
    &text[f.byte_start..f.byte_start + f.byte_len]
}

/// The base node a head node is paired with, by its `clause_matches` edge.
fn partner<'a>(m: &'a Model, head: &Node) -> &'a Node {
    let edge = m
        .edges
        .iter()
        .find(|e| e.kind == EdgeKind::ClauseMatches && e.from == head.id)
        .expect("a clause_matches edge from the head node");
    m.nodes
        .iter()
        .find(|n| n.id == edge.to)
        .expect("the base node")
}

/// The first occurrence of `word` in `clause` at or after `from`: its offset.
fn find_from(clause: &str, word: &str, from: usize) -> usize {
    from + clause[from..]
        .find(word)
        .unwrap_or_else(|| panic!("no {word:?} in {clause:?} after {from}"))
}

/// Checks the nodes of the model against the list: the same nodes, each with the
/// wording the list says. The offsets are found in the text of the files.
fn expect(m: &Model, wants: &[Want]) {
    for w in wants {
        let found: Vec<&Node> = clause_nodes(m)
            .into_iter()
            .filter(|n| {
                let f = n.clause.as_ref().expect("fields");
                n.path == w.path && f.side == w.side && f.block_kind == w.kind
            })
            .collect();
        assert_eq!(found.len(), 1, "{} {:?} {:?}", w.path, w.side, w.kind);
        let n = found[0];
        let f = n.clause.as_ref().expect("fields");
        assert_eq!(n.state, w.state, "{} {:?} state", w.path, w.side);
        let got = f.wording.as_ref();
        let Some(want) = &w.wording else {
            assert!(got.is_none(), "{} {:?}: {got:?}", w.path, w.side);
            continue;
        };
        let got = got.unwrap_or_else(|| panic!("{} {:?} has no wording", w.path, w.side));
        let (classes, rules) = (want.classes.to_vec(), want.rules.to_vec());
        assert_eq!(got.classes, classes, "{} {:?} classes", w.path, w.side);
        assert_eq!(got.rules, rules, "{} {:?} rules", w.path, w.side);
        assert_eq!(
            got.confidence_milli, want.confidence_milli,
            "{} {:?} confidence",
            w.path, w.side
        );
        assert_eq!(got.modals_cut, None, "{} {:?}", w.path, w.side);
        let text = text_of(w.path, w.side);
        let clause = clause_text(n, text);
        let mut at = 0;
        let mut modals = Vec::new();
        for &(word, entry, conf) in want.modals {
            at = find_from(clause, word, at);
            modals.push((f.byte_start + at, word.len(), entry.to_owned(), conf));
            at += word.len();
        }
        let have: Vec<_> = got
            .modals
            .iter()
            .map(|x| (x.start, x.len, x.entry.clone(), x.confidence_milli))
            .collect();
        assert_eq!(have, modals, "{} {:?} modals", w.path, w.side);
        let mut signals = Vec::new();
        for &(rule, side, needle) in want.signals {
            let node = if side == w.side { n } else { partner(m, n) };
            let theirs = clause_text(node, text_of(w.path, side));
            let start =
                node.clause.as_ref().expect("fields").byte_start + find_from(theirs, needle, 0);
            signals.push((rule, side, start, needle.len()));
        }
        let have: Vec<_> = got
            .signals
            .iter()
            .map(|x| (x.rule, x.side, x.start, x.len))
            .collect();
        assert_eq!(have, signals, "{} {:?} signals", w.path, w.side);
    }
    // No other node of those files has a node in the model.
    let mut paths: Vec<&str> = wants.iter().map(|w| w.path).collect();
    paths.sort_unstable();
    paths.dedup();
    for p in paths {
        let n = clause_nodes(m).iter().filter(|n| n.path == p).count();
        let w = wants.iter().filter(|w| w.path == p).count();
        assert_eq!(n, w, "{p}: the nodes of the file");
    }
}

fn adr(name: &str) -> &'static str {
    let files = review_testkit::wording_changes_files();
    files
        .into_iter()
        .map(|(p, _, _)| p)
        .find(|p| p.ends_with(name))
        .unwrap_or_else(|| panic!("no file {name}"))
}

fn pair(name: &str, kind: BlockKind, base: &'static [Modal], head: Words) -> [Want; 2] {
    [
        modals_only(adr(name), OLD, kind, MOD, base),
        Want {
            path: adr(name),
            side: NEW,
            kind,
            state: MOD,
            wording: Some(head),
        },
    ]
}

const MUST: Modal = ("must", "lc.must", 600);
const SHOULD: Modal = ("should", "ext.should", 500);

// ---- the scenario `wording_changes` --------------------------------------------

#[test]
fn the_model_of_wording_changes_is_checked_and_the_schema_version_is_2() {
    let m = checked(&review_testkit::wording_changes());
    assert_eq!(SCHEMA_VERSION, 2);
    assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    assert!(m.not_analyzed.is_empty(), "{:?}", m.not_analyzed);
}

#[test]
fn must_to_should_is_weakened_on_the_head_node_and_the_base_node_has_its_modal_only() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &pair(
            "0500-weakened.md",
            PARA,
            &[MUST],
            Words {
                classes: &[C::Weakened],
                rules: &[R::Down],
                confidence_milli: Some(500),
                modals: &[SHOULD],
                signals: &[],
            },
        ),
    );
}

#[test]
fn should_to_must_is_strengthened() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &pair(
            "0501-strengthened.md",
            PARA,
            &[SHOULD],
            Words {
                classes: &[C::Strengthened],
                rules: &[R::Up],
                confidence_milli: Some(500),
                modals: &[MUST],
                signals: &[],
            },
        ),
    );
}

#[test]
fn must_to_must_not_in_capitals_is_reversed() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &pair(
            "0502-reversed.md",
            PARA,
            &[("MUST", "caps.must", 1000)],
            Words {
                classes: &[C::Reversed],
                rules: &[R::Flip],
                confidence_milli: Some(1000),
                modals: &[("MUST NOT", "caps.must_not", 1000)],
                signals: &[],
            },
        ),
    );
}

#[test]
fn a_rule_that_is_added_or_removed_has_that_class_on_its_one_node() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &[Want {
            path: adr("0503-added-rule.md"),
            side: NEW,
            kind: PARA,
            state: DocState::Added,
            wording: Some(Words {
                classes: &[C::Added],
                rules: &[R::Add],
                confidence_milli: Some(900),
                modals: &[("shall", "lc.shall", 900)],
                signals: &[],
            }),
        }],
    );
    expect(
        &m,
        &[Want {
            path: adr("0504-removed-rule.md"),
            side: OLD,
            kind: PARA,
            state: DocState::Removed,
            wording: Some(Words {
                classes: &[C::Removed],
                rules: &[R::Remove],
                confidence_milli: Some(900),
                modals: &[("shall", "lc.shall", 900)],
                signals: &[],
            }),
        }],
    );
}

#[test]
fn a_condition_added_to_a_rule_is_rescoped_with_the_word_as_its_signal() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &pair(
            "0505-condition.md",
            PARA,
            &[MUST],
            Words {
                classes: &[C::Rescoped],
                rules: &[R::ScopeCondition],
                confidence_milli: Some(600),
                modals: &[MUST],
                signals: &[(R::ScopeCondition, NEW, "if")],
            },
        ),
    );
}

#[test]
fn a_quantifier_that_changes_is_rescoped_with_a_signal_on_each_side() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &pair(
            "0506-quantifier.md",
            PARA,
            &[MUST],
            Words {
                classes: &[C::Rescoped],
                rules: &[R::ScopeQuantifier],
                confidence_milli: Some(600),
                modals: &[MUST],
                signals: &[
                    (R::ScopeQuantifier, OLD, "Every"),
                    (R::ScopeQuantifier, NEW, "Each"),
                ],
            },
        ),
    );
}

#[test]
fn a_rule_that_is_only_re_wrapped_has_modals_on_both_nodes_and_no_class() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &[
            modals_only(adr("0507-wrapped.md"), OLD, PARA, MOD, &[MUST]),
            modals_only(adr("0507-wrapped.md"), NEW, PARA, MOD, &[MUST]),
        ],
    );
}

#[test]
fn a_modal_in_a_code_span_a_url_a_tag_or_a_whole_quote_is_not_a_modal() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &[
            plain(adr("0508-masked.md"), OLD, PARA, MOD),
            plain(adr("0508-masked.md"), NEW, PARA, MOD),
        ],
    );
}

#[test]
fn a_table_row_and_a_heading_carry_wording_like_a_paragraph() {
    let m = checked(&review_testkit::wording_changes());
    let weakened = |confidence| Words {
        classes: &[C::Weakened],
        rules: &[R::Down],
        confidence_milli: Some(confidence),
        modals: &[SHOULD],
        signals: &[],
    };
    expect(
        &m,
        &pair("0509-table.md", BlockKind::TableRow, &[MUST], weakened(500)),
    );
    expect(
        &m,
        &pair(
            "0510-heading.md",
            BlockKind::Heading,
            &[MUST],
            weakened(500),
        ),
    );
}

#[test]
fn an_added_file_and_a_removed_file_have_added_and_removed_on_their_rules_only() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &[
            plain(
                adr("0511-added-file.md"),
                NEW,
                BlockKind::Heading,
                DocState::Added,
            ),
            Want {
                path: adr("0511-added-file.md"),
                side: NEW,
                kind: PARA,
                state: DocState::Added,
                wording: Some(Words {
                    classes: &[C::Added],
                    rules: &[R::Add],
                    confidence_milli: Some(900),
                    modals: &[("shall", "lc.shall", 900)],
                    signals: &[],
                }),
            },
            plain(
                adr("0512-removed-file.md"),
                OLD,
                BlockKind::Heading,
                DocState::Removed,
            ),
            Want {
                path: adr("0512-removed-file.md"),
                side: OLD,
                kind: PARA,
                state: DocState::Removed,
                wording: Some(Words {
                    classes: &[C::Removed],
                    rules: &[R::Remove],
                    confidence_milli: Some(800),
                    modals: &[("do not", "lc.do_not", 800)],
                    signals: &[],
                }),
            },
        ],
    );
}

/// The exact pass across files pairs the rule that left `0513-from.md` with the
/// one that arrived in `0514-to.md`. The two nodes were `removed` and `added`
/// and held a class each, and a pair of equal text has none: both keep their
/// modals and lose the rest.
#[test]
fn a_rule_moved_to_another_file_keeps_its_modals_and_has_no_class() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &[
            modals_only(adr("0513-from.md"), OLD, PARA, MOD, &[MUST]),
            modals_only(adr("0514-to.md"), NEW, PARA, MOD, &[MUST]),
        ],
    );
    let edges: Vec<_> = m
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::ClauseMatches)
        .filter(|e| {
            m.nodes
                .iter()
                .any(|n| n.id == e.from && n.path == adr("0514-to.md"))
        })
        .collect();
    assert_eq!(edges.len(), 1);
}

#[test]
fn a_code_block_has_no_wording_even_with_a_modal_in_it() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &[
            plain(adr("0515-code.md"), OLD, BlockKind::CodeBlock, MOD),
            plain(adr("0515-code.md"), NEW, BlockKind::CodeBlock, MOD),
        ],
    );
}

#[test]
fn two_rules_in_one_paragraph_give_two_classes_and_their_rules() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &pair(
            "0516-both.md",
            PARA,
            &[MUST, SHOULD],
            Words {
                classes: &[C::Strengthened, C::Weakened],
                rules: &[R::Up, R::Down],
                confidence_milli: Some(500),
                modals: &[SHOULD, MUST],
                signals: &[],
            },
        ),
    );
}

#[test]
fn a_code_span_of_the_head_that_the_base_lacks_is_a_scope_reference() {
    let m = checked(&review_testkit::wording_changes());
    expect(
        &m,
        &pair(
            "0517-reference.md",
            PARA,
            &[MUST],
            Words {
                classes: &[C::Rescoped],
                rules: &[R::ScopeReference],
                confidence_milli: Some(600),
                modals: &[MUST],
                signals: &[(R::ScopeReference, NEW, "`lint --fix`")],
            },
        ),
    );
}

/// A check that does not depend on the table above: every modal of every node of
/// the scenario lies on the bytes of its entry, and a node has wording only when
/// it has a modal or a class.
#[test]
fn every_modal_lies_on_the_word_of_its_entry_and_wording_means_a_modal_or_a_class() {
    let m = checked(&review_testkit::wording_changes());
    let mut modals = 0;
    for n in clause_nodes(&m) {
        let f = n.clause.as_ref().expect("fields");
        let Some(w) = &f.wording else { continue };
        assert!(
            !w.modals.is_empty() || !w.classes.is_empty(),
            "{}: {w:?}",
            n.path
        );
        assert_eq!(w.classes.is_empty(), w.confidence_milli.is_none());
        assert!(w.signals.is_empty() || w.classes == [C::Rescoped]);
        assert!(w.classes.windows(2).all(|p| p[0] < p[1]));
        assert!(w.rules.windows(2).all(|p| p[0] < p[1]));
        let text = text_of(&n.path, f.side);
        for x in &w.modals {
            let word = &text[x.start..x.start + x.len];
            assert!(
                x.start >= f.byte_start && x.start + x.len <= f.byte_start + f.byte_len,
                "{}",
                n.path
            );
            let name = x
                .entry
                .split('.')
                .nth(1)
                .expect("an entry id")
                .replace('_', " ");
            assert!(
                word.eq_ignore_ascii_case(&name)
                    || word.eq_ignore_ascii_case(&name.replace("nt", "n't")),
                "{word:?} is not {:?}",
                x.entry
            );
            modals += 1;
        }
    }
    assert!(modals >= 20, "{modals} modal words");
}

// ---- the scenario `hostile_wording` ----------------------------------------------

/// The clause nodes of a file of `hostile_wording` (a suffix of its path).
fn in_file<'a>(m: &'a Model, name: &str) -> Vec<&'a Node> {
    clause_nodes(m)
        .into_iter()
        .filter(|n| n.path.ends_with(name))
        .collect()
}

#[test]
fn a_clause_of_100000_modals_keeps_16_and_says_so() {
    let m = checked(&review_testkit::hostile_wording());
    let nodes = in_file(&m, "0600-must.md");
    let head: Vec<_> = nodes
        .iter()
        .filter(|n| n.clause.as_ref().expect("fields").side == NEW)
        .collect();
    assert_eq!(head.len(), 1);
    let f = head[0].clause.as_ref().expect("fields");
    let w = f.wording.as_ref().expect("wording");
    assert_eq!(w.modals.len(), 16);
    assert_eq!(w.modals_cut, Some(true));
    assert_eq!(w.classes, [C::Added]);
    assert_eq!(w.rules, [R::Add]);
    assert_eq!(w.confidence_milli, Some(600));
    for (i, x) in w.modals.iter().enumerate() {
        assert_eq!((x.start, x.len), (f.byte_start + 5 * i, 4), "modal {i}");
        assert_eq!(x.entry, "lc.must");
    }
    // The base node, `One rule.`, has no modal word and no wording.
    let base: Vec<_> = nodes
        .iter()
        .filter(|n| n.clause.as_ref().expect("fields").side == OLD)
        .collect();
    assert_eq!(base.len(), 1);
    assert!(base[0].clause.as_ref().expect("fields").wording.is_none());
}

#[test]
fn a_clause_of_backticks_and_link_openers_has_no_wording() {
    let m = checked(&review_testkit::hostile_wording());
    let nodes = in_file(&m, "0601-ticks.md");
    assert!(!nodes.is_empty());
    for n in nodes {
        assert!(n.clause.as_ref().expect("fields").wording.is_none());
    }
}

#[test]
fn a_paragraph_of_5000_changed_code_spans_reads_at_most_16_of_each_side() {
    let m = checked(&review_testkit::hostile_wording());
    let nodes = in_file(&m, "0602-spans.md");
    assert_eq!(nodes.len(), 2, "one pair");
    let head = nodes
        .iter()
        .find(|n| n.clause.as_ref().expect("fields").side == NEW)
        .expect("a head node");
    let base = nodes
        .iter()
        .find(|n| n.clause.as_ref().expect("fields").side == OLD)
        .expect("a base node");
    let (hf, bf) = (
        head.clause.as_ref().expect("fields"),
        base.clause.as_ref().expect("fields"),
    );
    let w = hf.wording.as_ref().expect("wording");
    assert_eq!(w.classes, [C::Rescoped]);
    assert_eq!(w.rules, [R::ScopeReference]);
    assert_eq!(w.modals.len(), 1);
    let b = bf.wording.as_ref().expect("wording");
    assert!(b.classes.is_empty() && b.signals.is_empty());
    // The first 16 spans of each side: `s0000` and `s0010` of the base are in no
    // span of the head, and `h0000` and `h0010` of the head are in none of the
    // base. Each span is 7 bytes and a space follows it.
    let at = |f: &review_core::model::graph::ClauseFields, i: usize| f.byte_start + 8 * i;
    let got: Vec<_> = w.signals.iter().map(|x| (x.side, x.start, x.len)).collect();
    assert_eq!(
        got,
        [
            (OLD, at(bf, 0), 7),
            (OLD, at(bf, 10), 7),
            (NEW, at(hf, 0), 7),
            (NEW, at(hf, 10), 7),
        ]
    );
}

/// The stage stops in the long-named file with `clause_bytes`. The byte budget
/// itself is tested in `src/model/clause_stage.rs`, which can read `node_bytes`.
#[test]
fn the_wording_of_16000_clauses_stops_the_stage_with_clause_bytes() {
    let m = checked(&review_testkit::hostile_wording());
    assert_eq!(m.graph.incomplete, ["clause_bytes"]);
    let nodes = in_file(
        &m,
        "-whose-name-is-long-enough-to-make-every-node-of-the-file-cost-a-whole-lot-of-the-byte-budget.md",
    );
    // The removed paragraph `One rule.` of the base has no modal word.
    let nodes: Vec<_> = nodes
        .into_iter()
        .filter(|n| n.clause.as_ref().expect("fields").side == NEW)
        .collect();
    assert!(nodes.len() > 1_000 && nodes.len() < review_testkit::HOSTILE_WORDING_CLAUSES);
    for n in &nodes {
        let w = n
            .clause
            .as_ref()
            .expect("fields")
            .wording
            .as_ref()
            .expect("wording");
        assert_eq!(
            (w.classes.clone(), w.rules.clone()),
            (vec![C::Added], vec![R::Add])
        );
        assert_eq!(w.modals.len(), 1);
        assert_eq!(w.modals_cut, None);
    }
}

// ---- a pure line-ending change of a list or a quote (M3.3 review F1, F2) ------

/// A file whose line ends change from LF to CRLF and nothing else has no class on
/// any clause: a rule split over two lines with the indent of its list item reads
/// the same with both.
#[test]
fn a_line_ending_change_of_a_list_or_a_quote_gives_no_class() {
    let text = "# 0800 Ends\n\n- You MUST\n  NOT run it.\n\n1. Teams do\n   not skip it.\n\n> You SHALL\n> NOT skip it.\n\n- Notes live in the tracker.\n";
    let mut repo = RepoBuilder::new();
    repo.write("docs/adr/0800-ends.md", text.as_bytes());
    let base = repo.commit("base");
    repo.write(
        "docs/adr/0800-ends.md",
        text.replace('\n', "\r\n").as_bytes(),
    );
    let head = repo.commit("head");
    let s = Scenario { repo, base, head };
    let m = checked(&s);
    let nodes = clause_nodes(&m);
    assert!(!nodes.is_empty());
    for n in nodes {
        let f = n.clause.as_ref().expect("fields");
        let classes = f.wording.as_ref().map(|w| w.classes.clone());
        assert!(
            classes.is_none_or(|c| c.is_empty()),
            "{:?} {:?}",
            f.side,
            f.wording
        );
    }
}
