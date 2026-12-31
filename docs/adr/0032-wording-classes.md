# ADR 0032: The wording of clauses and its classes (M3.3)

Status: Accepted, 2026-12-30 (M3.3)

## Context
M3.1 (ADR 0030) says which clauses of a governance Markdown file a diff touches, and M3.2 (ADR 0031) pairs the clauses of the two sides. A reviewer of a rule file also needs to see that `must` became `should`, that a rule was added, or that a condition was put on one. M3.3 reads the modal words of each clause that becomes a node and, for a pair, says how the modal words and the scope words changed. The reference of every word, rule and class is `docs/lexicon.md`. The numbers come from spike C (`docs/superpowers/spikes/2026-12-27-m3-c-lexicon.md`).

The input is hostile. A clause can hold 100,000 `must `, a megabyte of backticks, or 5,000 code spans. A model checked by the verifier can list any number of modal words.

## Options
The unit of comparison:
1. Sentence nodes with an alignment pass. Not built. M3.1 and M3.2 made sentences evidence spans and never nodes, and spike B found few sentence moves. Filed as #169.
2. The wording of a whole clause, read as one text. Chosen. The cost is that two modal words in one clause are aligned by byte order, and one replaced by two shifts the alignment (#180).

Where a class lives:
1. On the `clause_matches` edge. Rejected. An unpaired clause has no edge, and the edge stays as M3.2 left it.
2. On the head node of the pair, and on the node of an unpaired clause. Chosen. The base node of a pair holds its modal words only, and the match edge links the two.

How many classes:
1. One class, with a fixed precedence. Rejected. `must` to `should` in one sentence and `should` to `must` in another of one paragraph fire two rules, and one class hides half of it.
2. A sorted list of classes and a list of the rules that fired. Chosen.

The lexicon id:
1. An enum. Rejected. ADR 0028 makes a new enum value a schema bump, and the lexicon should be able to grow.
2. A string such as `caps.must`, which the verifier checks against the table in the code. Chosen. Classes and rules are enums: a new class or rule is a bump, a new word is not.

## Decision
- **Where wording lives** (R107). `ClauseFields` gets one optional field `wording`, present on a heading, paragraph or table-row clause node that has a modal word or a class. It holds `classes` (sorted by rank, no repeats: `added` 0, `removed` 1, `strengthened` 2, `weakened` 3, `rescoped` 4, `reversed` 5), `rules` (sorted, no repeats), `confidence_milli` (present exactly when there is a class), `modals` (`start`, `len`, `entry`, `confidence_milli`; byte offsets in the file of the node's side, at most 16, in byte order), `modals_cut` (`true` when the clause has more than 16), and `signals` (`rule`, `side`, `start`, `len`; at most 16). A modal and a signal hold no text of the file. `reversed` is a sixth class, added by this ADR to the five of the spec: a polarity change at equal force fits none of the five.
- **The lexicon** (R108). `docs/lexicon.md` and `model/lexicon.rs` hold one table: the capital words of RFC 2119, `shall`, `never`, `always`, `do not`, `don't`, lower-case `must`, and lower-case `should` at confidence 500. Lower-case `may` and `MAY NOT` are left out. A match is a whole word, and the longest form wins. The two words of a form join across a gap of one to three units: a space, tab, `*` or `_`, or one line break with the prefix of its container (spaces, tabs and `>`), at most one line break (review F1, F2: a quote marker or a list indent must not split a form). Code spans, link destinations, bare URLs, inline HTML and a modal that is the whole quoted token are masked first, with the length kept. The mask is one pass. The scan reads each gap byte a bounded number of times (up to about three, because every two-word entry that starts with the word reads the gap, and `MAY` reads it again), so the work stays linear, and a step counter charges it. `LEXICON_VERSION` (2: the gap rule changed after review) and `LEXICON_HASH` (the SHA-256 of the table) are constants that a test recomputes. They are not a new input of `analyzer_version`, because `build.rs` already hashes all of `src/` into it (ADR 0012).
- **The class rules** (R109). A pair is compared as two whole clauses. Both sides without a modal give nothing. One side without gives `add` or `remove`. Both sides with a modal and the same count align the modals by byte order and give `up`, `down` or `flip`. Different counts compare the highest force and give `up_max`, `down_max`, `add_modal` or `remove_modal`. `rescoped` fires only when no modal rule fired: the condition words or the quantifier words differ as multisets, or the text inside a code span of one side is not a substring of the whole text of the other side, in ASCII lower case (`scope_reference`, which examines the first 16 spans of each side and reads the unmasked text, see #186). The confidence is the lowest of all modals of the node and of its partner, and the signals are listed only for `rescoped`. A pair of equal digests is skipped only when the lexicon entries found on the two sides are the same, in the same order: the digest folds Unicode white space that the lexicon does not read as a gap, so `must\u{a0}not` and `must not` have equal digests and different readings. This came from a security review finding. A clause with no partner is `added` (head) or `removed` (base). A pair made by the exact pass across files has equal digests and keeps its modal words and no class.
- **Bounds and the verifier** (R110). At most 16 modals and 16 signals for a node, 6 classes, 12 rules. Only clauses that become nodes are scanned, and the scan is linear in their text. A wording counts `wording_bytes`, which is 64 plus 160 for each modal and signal, toward the 8 MiB `clause_bytes` budget of ADR 0030, and the verifier counts the same bytes through `node_bytes`. `graph_wording` reads the counts of each node in its first pass over the nodes, before the byte budget is summed. Then, from the model alone: the block kind; a modal or a class; for each modal a range inside the clause, after the one before, an entry in the table, and a confidence the entry allows; `modals_cut` only with exactly 16 modals; classes and rules sorted, and the classes are the classes of the rules; the confidence; no class on the base end of a match edge, and for a clause with no partner no class or the one of its state by `add` or `remove`; signals only for exactly `rescoped`, of a scope rule, inside the head clause or, for side `old`, inside the base clause of the pair. From the blob: the text at each modal is its entry, as the lexicon matcher reads it, which puts the range on character boundaries, and the confidence is the one of the case of the text. The gap of a form is a run of any length (a line break takes the whole prefix of its container as one unit), and a model can name one byte range from many nodes, so the bytes read to match a modal are charged to the `MAX_TEXT_SCAN` budget that `graph_uses_text` uses, and the check ends with `graph_wording (node N: modal J: scan budget)` when it is spent. The cap on the prefix is none, since a cap would read a deeply indented re-wrap differently from its digest. The recompute rebuilds the stage and compares the whole model, so a swapped class, a dropped modal, a changed confidence, or a modal word inside a code span is found there (each tested).

## Bounds
| Bound | Value | Gives |
|---|---|---|
| Modal words listed for a node | 16 | `modals_cut` |
| Signals for a node | 16 | the first 16 |
| Code spans examined for `scope_reference` | 16 for each side | the rest are not read |
| Classes, rules for a node | 6, 12 | one of each kind exists |
| `wording_bytes` | 64 + 160 for each modal and signal | counts toward `clause_bytes` (8 MiB) |
| Scan work | linear in the text of the nodes | a step counter in tests |

The scan is linear: 100,000 `must ` in one clause, a megabyte of backticks and a megabyte of `](` stay within 40 steps for each byte (Task 55). The hostile scenario `hostile_wording` has 16,000 clauses of one modal each under a long path, and the stage stops at `clause_bytes` with them. The verifier does one pass over the match edges and one over the nodes, and a node with 100,000 forged modals is refused by its count with no step taken.

## What a class does not mean (P3)
A class says that the modal words or the scope words of a clause changed, and where. No word of the lexicon, of a rule or of a class says that a change is better or worse, or that it is fine. `weakened` says the modal word moved down the lexicon scale (`must` to `should`), and nothing about what the rule now asks. `rescoped` was right about half of 16 reads in spike C. `strengthened` and `weakened` have no test on real data (#159). `confidence_milli` is an ordering of how sure the table is that a word is a modal, not a probability, and it is not calibrated (#182). A word the lexicon leaves out gives no class: the absence of a class is not the absence of a change.

## Consequences
- `schema_version` stays 2 and unstable until M3.5 (ADR 0028). `wording` is optional, so a node without a modal has none, and `cli__schema` and the snapshots with a modal word change in the same commits as the code.
- Adding a word to the lexicon is not a schema change. Adding a class or a rule is.
- Known limits, each with an issue: no sentence pass (#169); the comparison is at clause level, so one modal replaced by two shifts the alignment (#180); the lexicon has gaps, among them lower-case `may`, `MAY NOT`, hyphen forms, `can`, `need to`, underscore emphasis and Unicode white space in a gap (#181); the confidence is uncalibrated (#182); only 16 code spans of each side are compared (#183); a cross-file move whose modals read differently but whose digests are equal gets no class (#184); a white-space-only change at the edge of the gap rule (four spaces against a line break, or a `>` indented four spaces) can still give `reversed`, because the digest folds white space and the gap rule counts units (#187); `strengthened` and `weakened` have no real-data test (#159); there is no governance corpus from other projects to calibrate or test on (#161); an id has no kind or container (#164).
- A clause with more than 16 modals lists the first 16 and says so. Its classes read all of them.

## Undo
Remove `wording`, `lexicon.rs`, `wording.rs`, the stage's reading of wording and `graph_wording`. `schema_version` stays 2 until M3.5. Each ruling names its own undo in ADR 0018.
