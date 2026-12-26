# ADR 0011: Two classification axes, and what may collapse

Status: Accepted, 2026-12-19

## Context
One class list with governance on top hides structure: a large governance rename would show as many "governance" hunks with the move gone. Move and AST heuristics map wrongly in 20 to 36 percent of file revisions ([differential-testing study](https://arxiv.org/pdf/2103.00141)). A marker in head such as `@generated` or `linguist-generated` lets an agent collapse logic by adding a line.

## Options
1. One precedence-ordered class list.
2. Two axes, with a strict rule for collapsing.

## Decision
Option 2. Each hunk has exactly one value on each axis.
- Change kind: moved, renamed, whitespace-only, mechanical (same-edit group), or edit. A group member that deviates is an edit with a deviates-from edge.
- Content kind: governance, test, config, generated or lockfile, or code.
- Only deterministic proofs collapse: a 100 percent rename with an unchanged mode; an exact move of a whole top-level item (function, class or section) in a parsed language; and a whitespace-only change in Rust, meaning an identical token sequence with literal bytes compared exactly. No other language counts as whitespace-only. A top-tier or flagged hunk never collapses, and neither does any mode change. Every candidate class (approximate moves, mechanical groups) stays expanded and shows a confidence.
- "Generated" comes only from paths in the base config. It is a label and a sort position, not a collapse. A head marker adds a "claims generated" flag and collapses nothing.
- Tier (ADR 0005) is a third attribute, set by path and independent of the two axes: `conftest.py` is top tier and content kind test.
- A hunk with no lines (pure rename or mode change, ADR 0009) has change kind renamed when only the path changed, otherwise edit.
- Flags only add attention: bidi, zero-width, control or confusable characters (these force the hunk expanded in any class), rules changed, claims generated, lockfile adds a new source, marked without opening.

## Update
Updated: 2026-12-25, M1.2 (ADR 0021). Content kind gains a seventh value, `prose` (`.md`, `.rst`, `.txt`, `.adoc` outside governance), and the kinds are now computed by path (R45, R46). Change kind `renamed` is emitted for a hunk with no lines whose file is a 100 percent rename with equal modes and equal blob ids; it is a label only, and M1 collapses nothing (the hunk stays listed in every tier). The flags `bidi`, `zero_width`, `control`, `claims_generated` and `lockfile_new_source` are emitted (R48 to R50). `confusable` is not yet (issue #67). `lockfile_new_source` reads `Cargo.lock` only (issue #66). An exact rename of a symlink is `edit`, not `renamed`, because a relative target means something else after the move (R52); a rename is `governance` by content kind if either path is (R51).

Updated: 2026-12-25, M1.3 (ADR 0022). Three more reasons join `not_analyzed`: `unsupported_language` (a file of content kind `code` or `test` with line hunks and no grammar, R58), `parse_error` and `parse_budget_exceeded` (R55, R56). Like `non_utf8` (R27), each leaves the file its line hunks, and none excuses a file that has no line hunks (R59, P4). A file that does not parse is a plain diff that stays listed.

Updated: 2026-12-25, M1.4 (ADR 0023). Change kind now also takes the values `moved`, `whitespace_only` and `mechanical`, as labels only: nothing collapses in M1. A hunk gets one only if it is eligible, meaning its tier is not `t0`, its flags are empty and its file has no mode change (R61). `whitespace_only` is Rust only, with literal bytes compared exactly (R63): a whole-file LF to CRLF conversion stays `edit`. `moved` covers whole Python and Rust definitions, paired by exact bytes exactly once on each side (R64). Markdown section moves wait for comrak (issue #75). `mechanical` is a group of at least 3 hunks with the same removed and added text, and it carries `confidence_milli` (R65). A deviant stays `edit`, and its `deviates-from` edge waits for M1.5 (R66). A label is a statement about bytes, not intent.

Updated: 2026-12-25, M1.4 review (ADR 0023). "Whitespace-only" means an identical token sequence, not identical behavior. A layout change can move a value that the program reads: `column!()` after a re-indent, `line!()` in a call broken over two lines, and any `line!()`, panic location or proc-macro span after an inserted line. The label stays a badge in M1. A later milestone that collapses on it must reopen this first.

## Consequences
Big mechanical changes show more expanded items than a tool that trusts heuristics. The reviewer can always see why.

## Undo
Loosen the collapse rule in a new ADR, with evidence from the corpus.
