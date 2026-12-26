# ADR 0023: Change kinds (moved, whitespace-only, mechanical)

Status: Accepted, 2026-12-25 (M1.4)

## Context
Until M1.3 a hunk had change kind `edit`, or `renamed` for a pure rename. ADR 0011 names three more kinds: `moved`, `whitespace-only` and `mechanical`. M1.4 emits them as labels. Nothing collapses in M1 (P4, ADR 0011), so a wrong label costs a reviewer a misleading badge and never hides a change. The spike (`docs/superpowers/spikes/2026-12-25-m1-4-change-kinds.md`, measured on macOS arm64, release builds, public data only) gives the numbers below. The rulings are R61 to R67 in ADR 0018. This ADR holds the detail.

## Options
Whitespace-only, token equality for Rust:
1. Kind and exact bytes (rule A). Rejected: it labeled 4,523 mutants of `a+b` to `a + b` inside a macro token tree, and a macro can observe the gap (`stringify!(a+b)` and `stringify!(a + b)` differ under rustc 1.100.1).
2. Rule A plus an adjacency bit and an in-macro bit for tokens inside a `token_*` node (rule B). Chosen. 0 false positives.
3. Rule B, and a `\r` before `\n` inside a token is ignored (rule C). Rejected for now. rustc folds CRLF to LF before lexing, so rule C is sound, but ADR 0011 says "literal bytes compared exactly". Under rule B a whole-file LF to CRLF conversion is labeled for 26.6 percent of files, and under rule C for 97.6 to 100 percent. The loss errs toward more attention. An issue tracks rule C and the wording change.

Moved:
1. Match a hunk against a fixed line range per item. Rejected: strict equality hits about 25 percent, because one separator blank line lands on one side or the other.
2. Tile the blank-trimmed hunk into whole root children, and pair by exact bytes. Chosen. It does not care which comments or attributes travel with the item.
3. A hunk label for item moves inside larger hunks. Rejected: real moves are file splits, and the moved items sit in whole-file hunks beside items that did not move. Item-level pairs belong to the M1.5 `moved-from` edge.

Mechanical:
1. Key by (removed text, added text) with no path and no context (K1). Chosen. It is what ADR 0011 names.
2. Add K2 for renames across different lines. Deferred with its own measurement. K1 sees only identical lines (10 of 30 call sites in a synthetic rename), and K2 forms noisy groups (`1` to `2` x 54) unless it has a gate of its own.
3. An edit-distance rule for noise or deviants. Rejected: `0.3.1` to `0.3.2` is one character, and edit distance found only 4 of 16 real deviants.

Where the facts come from:
1. A second parse for tokens and items. Rejected: it doubles the time (297 to 593 ms for 1 MiB) and the charge against `max_total_parse_bytes`.
2. Extract in the same parse, through a closure that sees the tree (R62). Chosen. The served-byte and callback counters are identical with and without the closure (1,571,025 and 7,650).

## Decision
- **Eligibility (R61).** A hunk with line changes may get one of the three kinds only if its tier is not `t0`, its flags are empty, and its file has no mode change. The order is `whitespace_only`, then `moved`, then `mechanical`. Any other hunk stays `edit`, and a zero-line hunk stays `edit` or `renamed`. Eligibility is part of the label, so "never collapses" is a property of the label and not of a later UI. The hunk id and fingerprint do not change (ADR 0013).
- **Same parse (R62).** `Parsers::parse_with` runs a closure on a clean tree and drops the tree. `check_with` is `parse_with` with an empty closure. R60 is read as: a tree is visible only inside that closure, and every walk in it is iterative. A walk counts nodes and stops at `3 * len + 4096`. The worst measured rate is 2.0 nodes per byte (`;` repeated 1,048,576 times). A side over the cap has no facts: no label, and not a parse reason. The engine keeps one side's facts while it parses the next, so at most two sides are in memory.
- **`whitespace_only` (R63).** Rust only, both sides clean, rule B with a `GAP` token for each run of non-whitespace bytes between tokens. A node that rustc reads as one token is one token here: comments, string and character literals, `lifetime` and `label`. A review found that `' a` gave the same tokens as `'a`, and rustc rejects it. The other multi-leaf nodes of the grammar (tree-sitter-rust 0.24.2) were swept: rustc reads their parts as separate tokens, or they are one leaf of the grammar already. The table test `every_multi_leaf_lexical_node_is_atomic_or_whitespace_tolerant` records each verdict. A hunk is whitespace-only if the tokens that touch its old byte range and the tokens that touch its new byte range are equal in number, kind, bits and bytes. No other language, and no CRLF folding.
- **`moved` (R64).** A pure removal and a pure insertion that each tile into whole definitions, with the same trimmed bytes, which occur exactly once on each side in the whole model. Both ends must be eligible, and ineligible hunks still count for ambiguity.
- **`mechanical` (R65).** A group of at least 3 eligible hunks with the same (removed digest, added digest), at least 16 non-whitespace bytes per hunk, not equal after dropping whitespace, and not only punctuation. Members carry `confidence_milli`, `size_pts * content_pts * (4 + file_pts) * 1000 / 392`. The weights are not calibrated.
- **Deviants (R66).** A deviant has the removed digest of a group and another added digest. A group of pure insertions (no removed lines) has no removed side to deviate from, so it owns no deviants. A deviant stays `edit`. The engine keeps `Relations` (moves and groups) for the M1.5 edges and does not serialize them.
- **The verifier (R67).** `change_kind_mismatch` accepts the three kinds only on an eligible hunk with lines, `whitespace_only` only in a Rust file and `moved` only in a Rust or Python file. `whitespace_only` and `moved` are also refused on a hunk whose `content_kind` is `generated` or `lockfile` and in a file that has any note in `not_analyzed` except `rename_limit_exceeded`, because the engine makes no proof there (R57, R59). `mechanical` is not refused: the engine groups any text file. A new code, `confidence_mismatch`, requires `confidence_milli` on `mechanical` hunks only, at most 1000. The byte proofs themselves are checked by the recompute only, the same trade as `parse_error` (issue #76).
- **Left out on purpose.** The byte prefilter (it saves about 10 ms per MiB and its soundness needs its own proof), sliding a hunk over shared lines (about 1 percent of same-file moves), K2, edit distance, and Markdown section moves (they wait for comrak, issue #75). The model gains one optional field, `confidence_milli`, and `schema_version` stays 0.

- **What the label does not mean.** `whitespace_only` means "same tokens", ADR 0011's definition. It does not mean "same behavior". Layout changes can change a value that the program reads without changing a token. Re-indenting `let c = column!();` changes `column!()`. Breaking `(1, line!())` over two lines changes `line!()`. Any inserted line shifts `line!()`, the line in a `panic!` message and in a `#[track_caller]` location, and the span line and column of every proc-macro input and compiler message after it. The review of M1.4 found this, and the owner's delegate decided to keep the definition and say so. A reviewer sees the label as a badge, and nothing hides a hunk in M1 (P4). A later milestone that collapses on this label has to reopen the question first. `layout_changes_that_move_line_and_column_values_are_still_whitespace_only` pins the decision.
- **The tree and the closure (R62).** The type of `R` stops a closure from returning a node, because a node borrows the tree. It does not stop `|t| t.clone()`: `tree_sitter::Tree` implements `Clone`. The engine's closures return plain data only (`Option<SideFacts>` at the one engine caller, in `parse_reason`). Review keeps that so, and the type of `R` there, and the compiler does not.

### Measured (spike, macOS arm64, release)
- **Data.** 5,289 Rust files (5,265 parse clean), 3,282 Python files, 10 crate version pairs, Python standard library pairs from 3.11 to 3.15, and this repo's history. Mutants come from a seeded generator, so runs repeat.
- **Tokens tile.** 5,137 of 5,265 clean Rust files (97.57 percent) tile with only ASCII whitespace between tokens. The other 128 files have 1,058 non-whitespace gap runs, all inside macro token trees.
- **Reflow.** 41,318 mutants, 113,600 hunks. Rule B with gap runs kept labels 99.94 percent. Failing closed on a gap labels 99.84 percent. The misses are tokens that the line diff moved between hunks, which is the safe direction.
- **False positives.** 0 under rule B in about 49 k single-site semantic hunks (44.5 k, plus 4.5 k adjacency hunks) and in 3,357 mixed files (63,377 hunks). Rule A had 4,523, all from macro adjacency. Cases with 0 labeled: a blank line inside a string (3,869 hunks), inside a raw string (204), after `/*` (788), a `\` line end in a string, a space added or removed inside a string, a changed comment, a line joined into a `//` comment.
- **Cost.** A 1 MiB Rust file parses in 300 to 307 ms. Parse plus token extraction takes 316 to 320 ms and 2.0 MiB more (173,251 tokens). The walk costs at most 1.00 node per byte on real files. A hunk lookup is 67 ns, and a full compare 435 ns.
- **Moves.** A tiled hunk with an exactly-once key pairs 80.4 percent of same-file Rust moves, 98.8 percent of cross-file ones and 98.3 percent of two adjacent items moved together. Python gives 79.7, 100 and 99.9 percent. In real data the label fires on about 0.1 percent of hunks: of about 16,400 real hunks, at most 14 removed and 11 added hunks would carry it. Item-level pairs in six real models are 86, 191, 64, 46, 9 and 98.
- **Twins.** 12.0 percent of Rust items (without generated binding crates) have an identical twin somewhere in the corpus, and none in the same file. Restricting `moved` to definitions of 2 or more lines cuts this to about 10 percent for Rust and 0.8 percent for Python.
- **Mechanical.** The gate passes 9, 9 and 103 groups (this repo by commit, this repo by merge, crate pairs) and removes every group the spike classed as noise (8.2 percent of groups of size 2 or more in the crate pairs). Cost with 5,000 hunks: 0.5 to 0.9 ms and at most 4.4 MiB.
- **Not measured.** Linux, x86_64, debug builds, stacks other than 256 KiB, the real rename tracker with moves, and any ground truth for "meaningful" groups. "Meaningful" is the spike author's reading of 34 samples.

## Known limits
- **Twins in files that are not parsed (F5).** A twin of a moved item inside a file that is not parsed (generated, a lockfile, a parse error, over the parse budget) is not a candidate, so it does not count for the exactly-once rule of `moved`. An item that moved and has such a twin can still be labeled `moved`. `moved` stays a statement about bytes, and nothing collapses in M1. The M1.4 lead files the issue.

## Consequences
The model gains three kinds and one optional number. Models and snapshots that carry them change, and so does `analyzer_version`. Each file that has eligible hunks costs one pass over its facts, with no extra parse. `check` builds the model twice, so it also extracts twice.

Risks:
- There is no ground truth for "meaningful" groups. The gate removes noise that the spike could name, and it may keep or drop groups a reviewer would judge otherwise.
- The confidence weights are a proposal. Calibration waits for the local corpus (M1.7).
- rustc's adjacency rules can change. Rule B keeps the bit and the bytes, so a new rule would show as a missed label and not as a wrong one. The pinned grammar's kind ids are valid only for that grammar and are never stored.
- A label is a statement about bytes. Two unrelated edits that remove and add the same item are `moved`, and a group of unrelated edits with the same text is `mechanical`. The docs say so.
- `moved` fires rarely at hunk level, so most real moves look like `edit` until the M1.5 edges.
- A lying label on an eligible hunk is caught by the recompute only. A model-only check cannot tell it from a true one.

## Undo
Stop setting the three kinds, drop `confidence_mismatch` and `confidence_milli`, and restore the exact `change_kind_mismatch` check. Keep `parse_with`, because it changes no behavior. Rule C needs a new ruling and an ADR 0011 wording change.
