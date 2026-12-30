//! Scenarios for the clause matcher in the model (M3.2, Task 53). Builders only:
//! the tests that use them live in `review-core` and `review-cli`. Every name and
//! text here is invented.
//!
//! Each file of `clause_matches` shows one thing, so a test can name the pairs it
//! expects. The scores are worked out by hand in the tests: the Dice score of the
//! sets of lower-cased words, in thousandths.

use crate::{RepoBuilder, Scenario};

/// `0300-edits.md`: one word of a paragraph changes, and another paragraph is
/// reworded.
const EDITS_BASE: &str = "\
# 0300 Edits

## Process

Keep each change small and run the checks before you merge.

Every release needs a named owner who signs the notes.

Reviewers read the diff first.
";

const EDITS_HEAD: &str = "\
# 0300 Edits

## Process

Keep each change small and run the checks before you release.

A named owner signs the release notes and the tag.

Reviewers read the diff first.
";

/// `0301-moved.md`: a paragraph goes from `Intake` to `Review`, two sections that
/// are on both sides.
const MOVED_BASE: &str = "\
# 0301 Moved

## Intake

Requests arrive through the tracker.

Each request names one owner.

## Review

Reviewers read the diff first.
";

const MOVED_HEAD: &str = "\
# 0301 Moved

## Intake

Each request names one owner.

## Review

Reviewers read the diff first.

Requests arrive through the tracker.
";

/// `0302-reordered.md`: the last of four steps goes to the front.
const REORDERED_BASE: &str = "\
# 0302 Reordered

## Steps

Open the change in the tracker.

Name an owner for the change.

Run the checks on the branch.

Close the change when it lands.
";

const REORDERED_HEAD: &str = "\
# 0302 Reordered

## Steps

Close the change when it lands.

Open the change in the tracker.

Name an owner for the change.

Run the checks on the branch.
";

/// `0303-heading.md`: a heading is renamed and its paragraph stays.
const HEADING_BASE: &str = "\
# 0303 Heading

## Review process

Reviewers read the diff first.
";

const HEADING_HEAD: &str = "\
# 0303 Heading

## Review steps

Reviewers read the diff first.
";

/// `0304-split.md`: one paragraph becomes two.
const SPLIT_BASE: &str = "\
# 0304 Split

Keep the diff small and run the checks before you open a pull request.
";

const SPLIT_HEAD: &str = "\
# 0304 Split

Keep the diff small and run the checks.

Before you open a pull request.
";

/// `0305-duplicates.md`: three equal paragraphs become two.
const DUPLICATES_BASE: &str = "\
# 0305 Duplicates

## Release

Tag every release.

Tag every release.

Tag every release.

Archive the notes.
";

const DUPLICATES_HEAD: &str = "\
# 0305 Duplicates

## Release

Tag every release.

Tag every release.

Archive the notes.
";

/// `0306-wrapped.md`: the words of a paragraph are the same and the line breaks
/// are not.
const WRAPPED_BASE: &str = "\
# 0306 Wrapped

Each change gets one reviewer who reads the diff and the tests before the merge.
";

const WRAPPED_HEAD: &str = "\
# 0306 Wrapped

Each change gets one reviewer who reads
the diff and the tests
before the merge.
";

/// The three files of the exact pass across files. `0307-source.md` loses two
/// paragraphs. One of them is added to `0308-target.md` alone and the other to
/// `0308-target.md` and `0309-other.md`.
const SOURCE_BASE: &str = "\
# 0307 Source

Owners rotate each quarter.

Escalate stalled work to the board.
";

const SOURCE_HEAD: &str = "\
# 0307 Source
";

const TARGET_BASE: &str = "\
# 0308 Target
";

const TARGET_HEAD: &str = "\
# 0308 Target

Owners rotate each quarter.

Escalate stalled work to the board.
";

const OTHER_BASE: &str = "\
# 0309 Other
";

const OTHER_HEAD: &str = "\
# 0309 Other

Escalate stalled work to the board.
";

/// `0311-partner.md`: a paragraph that is in the file twice loses its first copy.
/// The matcher pairs the head copy with the first base copy, which a hunk
/// deletes, and the second base copy, which no hunk meets, has no partner.
const PARTNER_BASE: &str = "\
# 0311 Partner

Archive the notes in the vault.

Name an owner for each release.

Archive the notes in the vault.
";

const PARTNER_HEAD: &str = "\
# 0311 Partner

Name an owner for each release and its notes.

Archive the notes in the vault.
";

/// A file that does not change.
const QUIET: &str = "\
# 0310 Quiet

Nothing here moves.

Nothing here moves either.
";

/// Matches of the clauses of governance Markdown files. Each file of
/// `docs/adr/` shows one rule of the stage:
///
/// * `0300-edits.md`: a modified paragraph (one word) and a reworded one.
/// * `0301-moved.md`: a paragraph that moves to another section.
/// * `0302-reordered.md`: a step that moves to the front of its section.
/// * `0303-heading.md`: a heading that is renamed.
/// * `0304-split.md`: a paragraph that is split in two.
/// * `0305-duplicates.md`: three equal paragraphs that become two.
/// * `0306-wrapped.md`: a paragraph that is only re-wrapped.
/// * `0307-source.md`, `0308-target.md`, `0309-other.md`: two paragraphs leave
///   the first. One arrives in the second alone, the other in the second and the
///   third, so only the first pair is unique on both sides.
/// * `0310-quiet.md`: unchanged, so it has no node.
/// * `0311-partner.md`: a paragraph of which a copy is deleted: the copy that
///   stays is a partner node, and the other copy has none.
pub fn clause_matches() -> Scenario {
    let files: [(&str, &str, &str); 12] = [
        ("docs/adr/0300-edits.md", EDITS_BASE, EDITS_HEAD),
        ("docs/adr/0301-moved.md", MOVED_BASE, MOVED_HEAD),
        ("docs/adr/0302-reordered.md", REORDERED_BASE, REORDERED_HEAD),
        ("docs/adr/0303-heading.md", HEADING_BASE, HEADING_HEAD),
        ("docs/adr/0304-split.md", SPLIT_BASE, SPLIT_HEAD),
        (
            "docs/adr/0305-duplicates.md",
            DUPLICATES_BASE,
            DUPLICATES_HEAD,
        ),
        ("docs/adr/0306-wrapped.md", WRAPPED_BASE, WRAPPED_HEAD),
        ("docs/adr/0307-source.md", SOURCE_BASE, SOURCE_HEAD),
        ("docs/adr/0308-target.md", TARGET_BASE, TARGET_HEAD),
        ("docs/adr/0309-other.md", OTHER_BASE, OTHER_HEAD),
        ("docs/adr/0310-quiet.md", QUIET, QUIET),
        ("docs/adr/0311-partner.md", PARTNER_BASE, PARTNER_HEAD),
    ];
    let mut repo = RepoBuilder::new();
    for (path, base, _) in files {
        repo.write(path, base.as_bytes());
    }
    let base = repo.commit("base");
    for (path, _, head) in files {
        repo.write(path, head.as_bytes());
    }
    let head = repo.commit("edit clauses");
    Scenario { repo, base, head }
}

/// `n` paragraphs, each the line `text(i)` and a blank line, under one heading.
fn paragraphs(title: &str, n: usize, text: impl Fn(usize) -> String) -> String {
    let mut s = format!("# {title}\n\n");
    for i in 0..n {
        s.push_str(&text(i));
        s.push_str("\n\n");
    }
    s
}

/// Sections `## s{i}`, each with one paragraph, under one title.
fn sections(title: &str, order: &[usize], body: impl Fn(usize) -> String) -> String {
    let mut s = format!("# {title}\n\n");
    for &i in order {
        s.push_str(&format!("## s{i:05}\n\n{}\n\n", body(i)));
    }
    s
}

/// Clauses in a section of the files of `hostile_clause_matching` that fit the
/// clause cap of one side (20,000), with the title.
pub const HOSTILE_SIBLINGS: usize = 9_999;

/// Governance documents that are hard to match, each inside the caps of the
/// Markdown stage (512 KiB a side, 20,000 clauses a side):
///
/// * `0400-too-many.md`: 100,000 identical one-letter paragraphs on the head side,
///   300,000 bytes. The parse cancel stops it (`parse_budget_exceeded`) before any
///   clause is made, and so before any matching.
/// * `0405-over-the-cap.md`: 20,001 identical paragraphs on the head side, 520,026
///   bytes. It parses, and it is one clause over the cap, so
///   `clause_budget_exceeded` and no matching.
/// * `0401-identical.md`: 19,999 identical paragraphs on both sides, and a few
///   words changed in 100 of them. Equal clauses, a queue of them for each
///   text.
/// * `0402-siblings.md`: 9,999 sibling sections of a heading and a paragraph
///   each, the last section moved to the front and every tenth paragraph
///   edited (the words of one clause in six, and 380,000 bytes a side).
/// * `0403-thousand.md`: the same paragraph 1,000 times, and every tenth one
///   edited.
/// * `0404-near.md`: 1,500 paragraphs that share five of their six words with
///   each other, all of them edited by one word.
///
/// Each file is a governance document of `docs/adr/`. The stage ends with
/// counters that the tests read and a model that is the same bytes on every run.
pub fn hostile_clause_matching() -> Scenario {
    let identical = |edited: bool| {
        paragraphs("0401 Identical", 19_999, |i| {
            if edited && i % 200 == 0 {
                "Keep it short and plain, and say it once.".to_owned()
            } else {
                "Keep it short and plain.".to_owned()
            }
        })
    };
    let sibling_text = |i: usize| format!("Rule {i} stays as written.");
    let siblings = |head: bool| {
        let mut order: Vec<usize> = (0..HOSTILE_SIBLINGS).collect();
        if head {
            order.rotate_right(1);
        }
        sections("0402 Siblings", &order, |i| {
            if head && i % 10 == 3 {
                format!("Rule {i} stays as written, or not.")
            } else {
                sibling_text(i)
            }
        })
    };
    let thousand = |edited: bool| {
        paragraphs("0403 Thousand", 1_000, |i| {
            if edited && i % 10 == 5 {
                "Run the checks before you merge, then tag.".to_owned()
            } else {
                "Run the checks before you merge.".to_owned()
            }
        })
    };
    let near = |edited: bool| {
        paragraphs("0404 Near", 1_500, |i| {
            let word = if edited { "after" } else { "before" };
            format!("Rule {i} check item {i} {word} step {i}.")
        })
    };
    let mut repo = RepoBuilder::new();
    repo.write(
        "docs/adr/0400-too-many.md",
        b"# 0400 Too many\n\nOne rule.\n",
    );
    repo.write("docs/adr/0401-identical.md", identical(false).as_bytes());
    repo.write("docs/adr/0402-siblings.md", siblings(false).as_bytes());
    repo.write("docs/adr/0403-thousand.md", thousand(false).as_bytes());
    repo.write("docs/adr/0404-near.md", near(false).as_bytes());
    repo.write(
        "docs/adr/0405-over-the-cap.md",
        b"# 0405 Over the cap\n\nOne rule.\n",
    );
    let base = repo.commit("base");
    repo.write(
        "docs/adr/0400-too-many.md",
        paragraphs("0400 Too many", 100_000, |_| "p".to_owned()).as_bytes(),
    );
    repo.write("docs/adr/0401-identical.md", identical(true).as_bytes());
    repo.write("docs/adr/0402-siblings.md", siblings(true).as_bytes());
    repo.write("docs/adr/0403-thousand.md", thousand(true).as_bytes());
    repo.write("docs/adr/0404-near.md", near(true).as_bytes());
    repo.write(
        "docs/adr/0405-over-the-cap.md",
        paragraphs("0405 Over the cap", 20_000, |_| {
            "Keep it short and plain.".to_owned()
        })
        .as_bytes(),
    );
    let head = repo.commit("hostile heads");
    Scenario { repo, base, head }
}
