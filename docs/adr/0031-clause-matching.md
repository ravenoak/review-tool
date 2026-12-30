# ADR 0031: Matching the clauses of two sides (M3.2)

Status: Accepted, 2026-12-30 (M3.2)

## Context
M3.1 (ADR 0030) says which clauses of a governance Markdown file a diff touches. A reviewer also needs to know which clause on the head side is the same clause as one on the base side, so that an edited rule reads as one change and not as one removal and one addition. M3.2 pairs the clauses of the two sides. The wording classes (M3.3) and the references (M3.4) build on the pairs.

The input is hostile. A file can hold 20,000 identical paragraphs, 50,000 headings or the same sentence a thousand times. A naive matcher is quadratic on each of these. The numbers come from spike B (`docs/superpowers/spikes/2026-12-27-m3-b-matching.md`) and from the measurements of Task 52 on this repository's own docs.

## Options
The measure of likeness between two clauses:
1. Edit distance on the text. Rejected. It is quadratic in the length of a clause and has no index.
2. Token-set Dice on the lower-cased Unicode words. Chosen. It is linear in the words, it has a rare-token index, and at 0.5 it read 57 of 59 hand-checked pairs right in the spike (2 near misses).
3. Containment (shared words over the smaller set). Not measured. Filed as #171.

The order of the passes:
1. One pass of Dice over all clauses. Rejected. It pairs a copied paragraph with the wrong copy and costs a pair for each two clauses.
2. The passes of spike B, cheapest and surest first: the hash of a whole section, equal blocks, section correspondence, duplicates, labels, Dice inside corresponding sections, Dice across sections through the index, then moves and reorders. Chosen.

Whether sentences are matched:
1. Yes, as a last pass. Not built. Spike B found 26 sentence moves against 560 block moves. Filed as #169.
2. No. Chosen for M3.2.

## Decision
- **Units and kinds** (R103). The clauses of M3.1. A heading pairs with a heading only. A table row pairs with a table row only, and front matter with front matter. A paragraph, an HTML block, a link definition and a code block are one class and pair with each other. Sections stay inside the matcher: a section is the run of clauses under one heading, and there are no section nodes.
- **Passes** (R103). In this order, and a clause or section that a pass pairs leaves the later passes.
  1. P0: a section whose whole subtree hash is equal on both sides. Largest section first. The heading pair is `section_exact`; a section that moved to another parent has its heading marked `moved`. When more than one section of equal hash and path waits on either side, the pairs say `ambiguous`.
  2. P1a and P1b: blocks with equal kind and equal text. First in the same section path, in document order (P1a; the pairs say `ambiguous` when the group has more than one clause on either side), then the clauses that P1a left, when exactly one of them is on each side (P1b, `moved` when the section differs). Exact pairs have `block_exact`.
  3. S: section correspondence for the sections that remain. Two sections correspond by the exact pairs they share (at least half of the smaller one, ties to the same path), then by the same path in order, then two unpaired parent sections through their paired children (at least half of the smaller number of children), in at most 8 rounds. The two roots always correspond. The heading clauses of corresponding sections pair here: `block_exact` when the text is equal, else `block_similar` with the Dice of the two heading texts as the score, which can be 0. A heading is never paired by its words alone.
  4. P1c: the duplicates that are left. Inside corresponding sections they pair in order. The rest pair by document order and say `ambiguous`.
  5. L: labels. A paragraph with a bold lead-in (at most 80 bytes) or a table row with a first cell (at most 60 bytes) that is unique on both sides inside a pair of corresponding sections pairs at Dice 0.15 or more.
  6. P2a and P2b: Dice at 0.5 or more, first inside corresponding sections (every pair when a section pair has at most 1,024, else a window of 4 each side by relative rank), then across sections through an index of words (a word in more than 32 clauses is not looked up; the 6 clauses that share most words, and the window). A pair whose sections do not correspond is `moved`.
  7. M: inside one pair of sections, the pairs off the longest increasing run are `reordered`. A heading pair is `moved` when the parents of its sections do not correspond.
  The tie order is a total order: the higher score, then the same section, then the nearer position, then the lower indices (I5).
- **Score** (R103). Thousandths of the Dice of the two word sets (a set above 128 words is its 128 smallest hashes). It is 1000 exactly when the text digests are equal, and at most 999 otherwise. The text digest includes the `#` marks of a heading, and the section key leaves them out, so a heading whose level changed pairs as `section_exact` with score 999 and `text_equal` false. A clause with no words scores 0, so two such clauses pair only when their text is equal. Heading keys are case-sensitive.
- **One to one** (R103). A head clause pairs with at most one base clause and the reverse.
- **Model** (R104). Edge kind `clause_matches` (rank 8) runs from the head clause (side `new`) to the base clause (side `old`) and has two evidence spans, the base span first. `Edge` gets one optional field `matched` with `via` (`section_exact`, `block_exact`, `label`, `block_similar`), `similarity_milli`, `text_equal`, `relation` (`in_place`, `moved`, `reordered`) and `ambiguous`. Provenance is `deterministic` when `text_equal` (and then `similarity_milli` is 1000) and `approximate` otherwise. `Edge::new` refuses this kind; `Edge::new_match` makes it and refuses the other combinations. `matched` is present on this kind and on no other. A matched clause has state `modified` on both sides, an unmatched head clause that a hunk meets stays `added` and an unmatched base clause `removed`. There is no new `DocState`: `text_equal` and `relation` carry the rest, so no state says "unchanged" and none says "same".
- **Nodes** (R104, amends ADR 0030). A clause node exists when a hunk of its side meets it, or when it is an end of a `clause_matches` edge. A partner that no hunk meets has the match edge and no `in_clause` edge. A pair of which no hunk meets either end has no node and no edge. The stage makes a pair as one unit, two nodes with their edges, and stops at the first unit that would pass a cap, so a cap never cuts a pair in two. The match edge is built before any node is pushed or any state is set: if it is refused, the two clauses are made as an unpaired `removed` and `added` clause.
- **Across files** (R105). After the files, a removed clause and an added clause of two different files with the same kind and text digest, each unique among the removed and the added clauses of the whole model, are paired with `block_exact`, `moved` and score 1000. Only clauses that already have a node take part. The pass is skipped after any cap stop.
- **Work** (R105). Every loop whose bound is not the length of the input ticks a counter: 64 Mi units for a file pair (`MAX_FILE_PAIR_WORK`), 256 Mi for the model (`MAX_MODEL_WORK`). A trip gives the file `clause_budget_exceeded`, no clause node on either side and its plain hunks (I6, P4). A tripped model counter trips every later file. The edge cap of M3.1 (50,000) and the byte cap (8 MiB) count `clause_matches` edges and partner nodes too, with the same `graph.incomplete` codes.
- **Verifier** (R106). `graph_match` runs with the model-only graph checks. Before any edge is read, the match edges times two must not exceed the clause nodes (each pair has two nodes of its own), and the 50,000 cap of M3.1 is shared with `in_clause`. Then, for each edge: the ends are clause nodes, `from` of side `new` and `to` of side `old`; the ends are in one file or, for `block_exact` with `moved`, equal text, no `ambiguous` and equal kinds, in two; `similarity_milli` is at most 1000 and is 1000 exactly when `text_equal`; provenance is `deterministic` exactly when `text_equal`; `text_equal` is whether the two text digests are equal; the kinds pair by the matcher's own gate; `block_exact` needs equal text, and so does `section_exact` unless both ends are headings; `ambiguous` needs `block_exact` or `section_exact`; `evidence_total` is 2 and the evidence is the base span then the head span; each node is in at most one match; a hunk meets one end at least. No rule limits `relation` beyond the cross-file one. The recompute rebuilds the stage and compares the whole model, so a forged pair, a missing pair, a wrong score, `via`, `relation` or `ambiguous` is found there (tested: two honest pairs with their bases swapped pass every local rule and fail the recompute).

## Bounds
| Bound | Value | Gives |
|---|---|---|
| Work units for a file pair | 64 Mi | `clause_budget_exceeded` |
| Work units for a model | 256 Mi | `clause_budget_exceeded` for later files |
| Postings of a word looked up, candidates for a clause, window | 32, 6, 4 each side | the clause goes unpaired from this pass |
| Words in a set | 128 (the smallest hashes above that) | a sketch |
| `clause_matches` edges | 50,000 with `in_clause` edges | `graph.incomplete`: `clause_edges` |

Measured on macOS, Apple Silicon, release build, 2026-12-30 (Linux and x86_64 are not measured, #158): 20 adjacent history pairs of `docs/adr/*.md`, 770 clauses and 120,913 work units in 699 microseconds in total; the largest pair (about 75 KB a side), 21,135 units in 123 microseconds; the 46 files of `docs/` matched with themselves, 251,842 units in 946 microseconds. The spike's real maximum was 966 blocks and about 150,000 units. The linear tests count units against `40 * n * (floor(log2 n) + 1)`: 100,000 identical clauses used 12,700,074 (ratio 7.5), 30,000 identical sections 7,680,182, 20,000 near-equal paragraphs 9,576,854 (ratio 31.9, the worst of these, because each clause is scored). The bound is measured on these inputs and is not a proof for every input: a section pair of 32 by 32 paragraphs of unique words scores every pair (P2a, up to 257 steps each, about 8,000 units for a clause, ratio 736 against the 40), and a file in which every word has 32 postings reads them all (P2b, ratio 5,835). Both stay linear in the clauses and the counters stop them. One 512 KiB file of 128 distinct short words spends the 64 Mi file limit and four of them the 256 Mi model limit, so every later governance file then has `clause_budget_exceeded` with its reason. That is by design and cheap to cause (#172). The `hostile_clause_matching` scenario makes 5,784 clause nodes and 8,296 edges and spends 5,752,465 units, about 2 percent of the model limit.

## What a match does not mean (P3)
A `clause_matches` edge says that the engine paired two clauses by the pass named in `via`, with the score in `similarity_milli`, and where each lies. It does not say that the two mean the same, that the rule got better or worse, or that the change is safe. `text_equal` says the normalized texts are equal (white space collapsed) and nothing about the meaning. A miss shows as one removed and one added clause, which is the cheaper error. A false match shows as one `modified` pair of two unrelated clauses. The spike read 2 pairs of 59 wrong at 0.5, and #170 tracks the rate on real history. A heading paired by its section shows `block_similar` even when its score is 0 (#176).

## Consequences
- The M3.1 rule that every node meets a hunk changes as stated above. Verifier and tests follow it. ADR 0030 carries a note.
- `modified` now means "an end of a match edge". It is not a verdict.
- Known limits, each with an issue: no sentence pass (#169); the miss rate (#170); no containment measure (#171); the bound of the index pass under adversarial postings (#172); no unit test of the per-file work trip (#173); two stage mutations not run (#174); the cost of the hostile scenario in debug builds (#175); renamed Markdown files (#91) and re-nesting (#160) are not grouped; an id has no kind or container (#164); duplicates are paired by document order, not by the diff, and the leftovers that P1b and P1c pair afterwards from such a group are not flagged `ambiguous` (#177); the section path is a 64-bit value (#178).
- A spent model counter turns every later file into `clause_budget_exceeded`. The reason is on each file.

## Undo
Remove `clause_match.rs`, the `clause_matches` edge kind, `matched` and the stage's pairing, and put back the node rule of ADR 0030 (a node only where a hunk meets). `schema_version` stays 2 and unstable until M3.5 (ADR 0028). Each ruling names its own undo in ADR 0018.
