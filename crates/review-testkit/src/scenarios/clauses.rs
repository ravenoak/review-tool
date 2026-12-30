//! Scenarios for the clause stage (M3.1, Task 50). Builders only: the tests that
//! use them live in `review-core` and `review-cli`. Every name and text here is
//! invented.

use crate::{RepoBuilder, Scenario};

/// The `AGENTS.md` of `governance_clauses` at `base`.
const RULES_BASE: &str = "\
# Working rules

Keep each change small. Run the checks before you open a pull request.

## Review

Every change needs a second reader. Reviewers read the diff first.

| Check | Owner |
|---|---|
| Format | Author |
| Lint | Author |
| Docs | Reviewer |

## Notes

The wording of this file is stable.
";

/// The same file at `head`: the first paragraph is reworded, the last table row
/// is gone and a section is added at the end.
const RULES_HEAD: &str = "\
# Working rules

Keep each change small. Run the checks and read the diff before you open a pull request.

## Review

Every change needs a second reader. Reviewers read the diff first.

| Check | Owner |
|---|---|
| Format | Author |
| Lint | Author |

## Notes

The wording of this file is stable.

## Releases

Tag a release only from the main branch.
";

const DECISION_BASE: &str = "\
# 0100 Example decision

## Status

Proposed.

## Decision

We keep one list of options. Each option has an owner.
";

const DECISION_HEAD: &str = "\
# 0100 Example decision

## Status

Proposed.

## Decision

We keep one list of options. Each option has an owner and a date.
";

const RETIRED: &str = "\
# 0101 Retired idea

This note is retired.

See the later note for the current text.
";

const ADDED: &str = "\
# 0102 Added note

The team keeps notes short.

- first item
- second item
";

const RENAMED_BASE: &str = "\
# 0103 Renamed note

First paragraph stays the same, and so does its length.

Second paragraph holds the old wording of the rule.

Third paragraph stays the same too, with some more words.
";

const RENAMED_HEAD: &str = "\
# 0103 Renamed note

First paragraph stays the same, and so does its length.

Second paragraph holds the new wording of the rule.

Third paragraph stays the same too, with some more words.
";

const GUIDE_BASE: &str = "\
# Guide

Keep each change small. Run the checks before you open a pull request.
";

const GUIDE_HEAD: &str = "\
# Guide

Keep each change small. Run the checks and read the diff before you open a pull request.
";

/// A governance document with one modified paragraph, one added section and one
/// removed table row (`AGENTS.md`), a modified decision (`docs/adr/0100-...`), a
/// deleted, an added and a renamed governance file, and two files that get no
/// clause node: a Markdown file that is not governance (`docs/guide.md`, the
/// same edit as `AGENTS.md`) and a governance file that is not Markdown
/// (`docs/adr/0104-data.txt`).
///
/// Clause nodes: 5 in `AGENTS.md` (the old and the new paragraph, the removed
/// row, the new heading and its paragraph), 2 in the decision, 3 removed in the
/// retired note, 4 added in the new note (a heading, a paragraph and two list
/// items), 2 in the renamed note: 16, each with one `in_clause` edge.
pub fn governance_clauses() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("AGENTS.md", RULES_BASE.as_bytes());
    repo.write("docs/adr/0100-example.md", DECISION_BASE.as_bytes());
    repo.write("docs/adr/0101-retired.md", RETIRED.as_bytes());
    repo.write("docs/adr/0103-old-name.md", RENAMED_BASE.as_bytes());
    repo.write("docs/adr/0104-data.txt", b"limit: 3\nowner: nobody\n");
    repo.write(
        "docs/adr/0105-unchanged.md",
        b"# 0105 Unchanged\n\nNothing here moves.\n",
    );
    repo.write("docs/guide.md", GUIDE_BASE.as_bytes());
    let base = repo.commit("base");
    repo.write("AGENTS.md", RULES_HEAD.as_bytes());
    repo.write("docs/adr/0100-example.md", DECISION_HEAD.as_bytes());
    repo.remove("docs/adr/0101-retired.md");
    repo.write("docs/adr/0102-added.md", ADDED.as_bytes());
    repo.remove("docs/adr/0103-old-name.md");
    repo.write("docs/adr/0103-new-name.md", RENAMED_HEAD.as_bytes());
    repo.write("docs/adr/0104-data.txt", b"limit: 4\nowner: nobody\n");
    repo.write("docs/guide.md", GUIDE_HEAD.as_bytes());
    let head = repo.commit("edit governance and prose");
    Scenario { repo, base, head }
}

/// The side cap of the Markdown parser, in bytes (512 KiB).
pub const HOSTILE_MARKDOWN_SIDE_CAP: usize = 512 * 1024;

/// A table of one header row and rows of `x`: comrak fills the missing cells, so
/// one byte becomes 2.5 nodes and the parse needs about 70 callbacks per KiB. At
/// 64 KiB the parse is cancelled after `len / 64 + 1024` callbacks.
pub fn hostile_table(len: usize) -> String {
    let mut s = String::from("|a|a|a\n|-|-|-\n");
    while s.len() < len {
        s.push_str("x\n");
    }
    s.truncate(len);
    s
}

/// `n` paragraphs of one word each.
pub fn many_paragraphs(n: usize) -> String {
    "p\n\n".repeat(n)
}

/// Text of exactly `len` bytes: one paragraph of words, so the parser reads it
/// as one block.
pub fn one_long_paragraph(len: usize) -> String {
    let mut s = String::with_capacity(len + 8);
    while s.len() < len {
        s.push_str("word ");
    }
    s.truncate(len);
    s
}

/// Three governance documents whose head side is a hostile input, one for each
/// reason the clause stage can give:
///
/// * `docs/adr/0200-too-large.md`: 512 KiB and one byte. Over the side cap, so
///   `parse_budget_exceeded` and no parse.
/// * `docs/adr/0201-table.md`: a 64 KiB table that cancels the parse, so
///   `parse_budget_exceeded`.
/// * `docs/adr/0202-paragraphs.md`: 20,001 paragraphs, one over the clause cap,
///   so `clause_budget_exceeded`.
///
/// Each file keeps its plain line hunks and is listed in `not_analyzed`; no file
/// has a clause node.
pub fn hostile_markdown() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(
        "docs/adr/0200-too-large.md",
        b"# 0200 Too large\n\nA short rule.\n",
    );
    repo.write(
        "docs/adr/0201-table.md",
        b"# 0201 Table\n\n|a|b|\n|-|-|\n|c|d|\n",
    );
    repo.write(
        "docs/adr/0202-paragraphs.md",
        b"# 0202 Paragraphs\n\nOne rule.\n",
    );
    let base = repo.commit("base");
    let mut large = String::from("# 0200 Too large\n\n");
    large.push_str(&one_long_paragraph(
        HOSTILE_MARKDOWN_SIDE_CAP + 1 - large.len(),
    ));
    repo.write("docs/adr/0200-too-large.md", large.as_bytes());
    repo.write(
        "docs/adr/0201-table.md",
        hostile_table(64 * 1024).as_bytes(),
    );
    repo.write(
        "docs/adr/0202-paragraphs.md",
        many_paragraphs(20_001).as_bytes(),
    );
    let head = repo.commit("hostile heads");
    Scenario { repo, base, head }
}
