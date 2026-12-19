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
- Only deterministic proofs collapse: an exact move, a 100 percent rename, and whitespace-only changes in languages where whitespace has no meaning. Python, YAML, Makefile and Markdown never count as whitespace-only. Every candidate class (approximate moves, mechanical groups) stays expanded and shows a confidence.
- "Generated" comes only from paths in the base config. A head marker adds a "claims generated" flag and collapses nothing.
- Flags only add attention: bidi, zero-width, control or confusable characters (these force the hunk expanded in any class), rules changed, claims generated, lockfile adds a new source, marked without opening.

## Consequences
Big mechanical changes show more expanded items than a tool that trusts heuristics. The reviewer can always see why.

## Undo
Loosen the collapse rule in a new ADR, with evidence from the corpus.
