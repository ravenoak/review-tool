//! Scenarios for the wording of clauses (M3.3, Task 57). Builders only: the tests
//! that use them live in `review-core` and `review-cli`. Every name and text here
//! is invented.
//!
//! Each file of `wording_changes` shows one rule, so a test can name the classes
//! it expects. `wording_changes_files` gives the texts, so a test can find a word
//! in a file without a second copy of it.

use super::HOSTILE_MARKDOWN_SIDE_CAP;
use crate::{RepoBuilder, Scenario};

/// One file of a scenario: its path, its text at the base commit (`None` for a
/// file that is added) and its text at the head commit (`None` for a file that
/// is deleted).
pub type WordingFile = (&'static str, Option<&'static str>, Option<&'static str>);

/// The files of `wording_changes`, in path order. All are under `docs/adr/`, so
/// their content kind is governance.
///
/// * `0500-weakened.md`: `must` becomes `should`.
/// * `0501-strengthened.md`: `should` becomes `must`.
/// * `0502-reversed.md`: `MUST` becomes `MUST NOT`.
/// * `0503-added-rule.md`: a paragraph with `shall` is added.
/// * `0504-removed-rule.md`: a paragraph with `shall` is removed.
/// * `0505-condition.md`: a condition (`if they leak`) is added to a rule.
/// * `0506-quantifier.md`: `Every` becomes `Each`.
/// * `0507-wrapped.md`: a rule is re-wrapped and nothing else.
/// * `0508-masked.md`: `must` inside a code span, a URL and an HTML tag, and
///   `"always"` as a whole quoted token. None of them is a modal word.
/// * `0509-table.md`: a table row with `must` becomes `should`.
/// * `0510-heading.md`: a heading with `must` becomes `should`.
/// * `0511-added-file.md`: a file is added.
/// * `0512-removed-file.md`: a file is deleted.
/// * `0513-from.md`, `0514-to.md`: a rule moves from the first file to the second.
/// * `0515-code.md`: a code block with `must` is edited. A code block has no
///   wording.
/// * `0516-both.md`: one paragraph of two rules, one up and one down.
/// * `0517-reference.md`: a code span of the head is in no code span of the base.
pub fn wording_changes_files() -> Vec<WordingFile> {
    vec![
        (
            "docs/adr/0500-weakened.md",
            Some("# 0500 Weakened\n\nEach release must name an owner.\n"),
            Some("# 0500 Weakened\n\nEach release should name an owner.\n"),
        ),
        (
            "docs/adr/0501-strengthened.md",
            Some("# 0501 Strengthened\n\nEach review should read the diff first.\n"),
            Some("# 0501 Strengthened\n\nEach review must read the diff first.\n"),
        ),
        (
            "docs/adr/0502-reversed.md",
            Some("# 0502 Reversed\n\nEvery pull request MUST include a test.\n"),
            Some("# 0502 Reversed\n\nEvery pull request MUST NOT include a test.\n"),
        ),
        (
            "docs/adr/0503-added-rule.md",
            Some("# 0503 Added rule\n\nNotes live in the tracker.\n"),
            Some(
                "# 0503 Added rule\n\nNotes live in the tracker.\n\nOwners shall archive every note.\n",
            ),
        ),
        (
            "docs/adr/0504-removed-rule.md",
            Some(
                "# 0504 Removed rule\n\nReviewers shall sign the log.\n\nNotes live in the tracker.\n",
            ),
            Some("# 0504 Removed rule\n\nNotes live in the tracker.\n"),
        ),
        (
            "docs/adr/0505-condition.md",
            Some("# 0505 Condition\n\nDeploy keys must be rotated.\n"),
            Some("# 0505 Condition\n\nDeploy keys must be rotated if they leak.\n"),
        ),
        (
            "docs/adr/0506-quantifier.md",
            Some("# 0506 Quantifier\n\nEvery service must keep a log.\n"),
            Some("# 0506 Quantifier\n\nEach service must keep a log.\n"),
        ),
        (
            "docs/adr/0507-wrapped.md",
            Some("# 0507 Wrapped\n\nOperators must check\nthe queue before they leave.\n"),
            Some("# 0507 Wrapped\n\nOperators must check the queue\nbefore they leave.\n"),
        ),
        (
            "docs/adr/0508-masked.md",
            Some(
                "# 0508 Masked\n\nNotes list the `must` flag, the page https://example.test/must and the <must> tag.\n",
            ),
            Some(
                "# 0508 Masked\n\nNotes list the `must` flag, the page https://example.test/must and the <must> tag, plus the \"always\" token.\n",
            ),
        ),
        (
            "docs/adr/0509-table.md",
            Some(
                "# 0509 Table\n\n| Role | Duty |\n| --- | --- |\n| Owner | must sign the notes |\n",
            ),
            Some(
                "# 0509 Table\n\n| Role | Duty |\n| --- | --- |\n| Owner | should sign the notes |\n",
            ),
        ),
        (
            "docs/adr/0510-heading.md",
            Some("# 0510 Heading\n\n## Reviewers must read\n\nNotes live in the tracker.\n"),
            Some("# 0510 Heading\n\n## Reviewers should read\n\nNotes live in the tracker.\n"),
        ),
        (
            "docs/adr/0511-added-file.md",
            None,
            Some("# 0511 Added file\n\nStewards shall file the minutes.\n"),
        ),
        (
            "docs/adr/0512-removed-file.md",
            Some("# 0512 Removed file\n\nReviewers do not sign the old ledger.\n"),
            None,
        ),
        (
            "docs/adr/0513-from.md",
            Some("# 0513 From\n\nTeams must tag every release.\n\nNotes live in the tracker.\n"),
            Some("# 0513 From\n\nNotes live in the tracker.\n"),
        ),
        (
            "docs/adr/0514-to.md",
            Some("# 0514 To\n\nNotes live in the tracker.\n"),
            Some("# 0514 To\n\nNotes live in the tracker.\n\nTeams must tag every release.\n"),
        ),
        (
            "docs/adr/0515-code.md",
            Some("# 0515 Code\n\n```text\nrun it, you must\n```\n"),
            Some("# 0515 Code\n\n```text\nrun it, you must, now\n```\n"),
        ),
        (
            "docs/adr/0516-both.md",
            Some("# 0516 Both\n\nTeams must tag the build and should note the release.\n"),
            Some("# 0516 Both\n\nTeams should tag the build and must note the release today.\n"),
        ),
        (
            "docs/adr/0517-reference.md",
            Some("# 0517 Reference\n\nRun the `lint` step, which must pass.\n"),
            Some("# 0517 Reference\n\nRun the `lint --fix` step, which must pass.\n"),
        ),
    ]
}

/// Two commits that change the wording of governance Markdown files: see
/// `wording_changes_files`.
pub fn wording_changes() -> Scenario {
    let files = wording_changes_files();
    let mut repo = RepoBuilder::new();
    for (path, base, _) in &files {
        if let Some(text) = base {
            repo.write(path, text.as_bytes());
        }
    }
    let base = repo.commit("base");
    for (path, _, head) in &files {
        match head {
            Some(text) => repo.write(path, text.as_bytes()),
            None => repo.remove(path),
        }
    }
    let head = repo.commit("change the wording");
    Scenario { repo, base, head }
}

/// How many one-modal clauses the long-named file has.
pub const HOSTILE_WORDING_CLAUSES: usize = 16_000;

/// A path long enough that a clause node costs about 600 bytes with its wording,
/// so `HOSTILE_WORDING_CLAUSES` of them pass the 8 MiB budget of the clause stage.
const LONG_NAME: &str = "0603-many-clauses-with-one-modal-word-each-in-a-file-whose-name-is-long-enough-to-make-every-node-of-the-file-cost-a-good-deal-of-the-byte-budget.md";

/// Governance documents with a lot of wording, each inside the caps of the
/// Markdown stage:
///
/// * `0600-must.md`: one clause of 100,000 `must ` (500,000 bytes) on the head
///   side. The scan reads all of it, the node keeps 16 modal words and says
///   `modals_cut`.
/// * `0601-ticks.md`: one clause of backticks and `](` up to the size cap of a
///   side, on the head side. It has no modal word, so it has no wording.
/// * `0602-spans.md`: one paragraph of 5,000 code spans and a `must`, with every
///   tenth span changed. Only the first 16 spans of each side are read.
/// * The long-named file (`LONG_NAME`, last in path order, since the stage stops
///   in it): `HOSTILE_WORDING_CLAUSES` clauses of one modal word each on the head
///   side. Their nodes pass the byte budget of the stage, which stops with
///   `clause_bytes`.
pub fn hostile_wording() -> Scenario {
    let spans = |head: bool| {
        let mut s = String::from("# 0602 Spans\n\n");
        for i in 0..5_000 {
            if head && i % 10 == 0 {
                s.push_str(&format!("`h{i:04}` "));
            } else {
                s.push_str(&format!("`s{i:04}` "));
            }
        }
        s.push_str("must hold.\n");
        s
    };
    let mut repo = RepoBuilder::new();
    repo.write("docs/adr/0600-must.md", b"# 0600 Must\n\nOne rule.\n");
    repo.write("docs/adr/0601-ticks.md", b"# 0601 Ticks\n\nOne rule.\n");
    repo.write(
        format!("docs/adr/{LONG_NAME}"),
        b"# 0603 Many\n\nOne rule.\n",
    );
    repo.write("docs/adr/0602-spans.md", spans(false).as_bytes());
    let base = repo.commit("base");
    repo.write(
        "docs/adr/0600-must.md",
        format!("# 0600 Must\n\n{}\n", "must ".repeat(100_000)).as_bytes(),
    );
    let mut ticks = String::from("# 0601 Ticks\n\n");
    while ticks.len() + 3 < HOSTILE_MARKDOWN_SIDE_CAP - 8 {
        ticks.push_str("`](");
    }
    ticks.push('\n');
    repo.write("docs/adr/0601-ticks.md", ticks.as_bytes());
    let mut many = String::from("# 0603 Many\n\n");
    for i in 0..HOSTILE_WORDING_CLAUSES {
        many.push_str(&format!("Rule {i} must hold.\n\n"));
    }
    repo.write(format!("docs/adr/{LONG_NAME}"), many.as_bytes());
    repo.write("docs/adr/0602-spans.md", spans(true).as_bytes());
    let head = repo.commit("hostile wording");
    Scenario { repo, base, head }
}
