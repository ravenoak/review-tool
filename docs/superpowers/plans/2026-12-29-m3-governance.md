# M3 Governance View Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A clause-level view of changed governance Markdown in the model JSON: clause nodes, matches between base and head clauses, wording classes from a documented lexicon, reference checks against the head tree, and a flag for a rule edited together with code it names. Engine and JSON only. M2 (UI) comes after (decision D16, answered 2026-12-27).

**Architecture:** comrak parses each side of a changed governance Markdown file under counters. Sections and blocks become clauses, sentences are evidence spans. A deterministic matcher pairs clauses (section hash, exact text, section correspondence, token Dice). A lexicon labels modal wording. A reference scan checks paths, ADR numbers, task names and cargo aliases against the head tree and runs nothing. The verifier treats the model as hostile and recomputes it.

**Tech Stack:** Rust workspace (`review-core`, `review-cli`, `review-testkit`); `comrak =1.4.0` (default features off), `unicode-segmentation 1.14.0`; schemars schema (ADR 0028) with the test-only validator.

**Spec:** `docs/superpowers/specs/2026-12-19-review-tool-design.md` (M3, line 124; Graph section). **Spikes:** `docs/superpowers/spikes/2026-12-27-m3-a-crates.md`, `-b-matching.md`, `-c-lexicon.md` (public data only). **Approved plan:** `~/.claude/plans/` (M3 design, 2026-12-29); the decisions table is repeated below.

## Global Constraints

- Public repo: invented names in fixtures; never name a private repo, path or change; corpus changes are C1, C2 and never counted. `task privacy` before every PR.
- I2 never execute reviewed code: no `std::process::Command` in our crates outside test support; nothing is built, run or fetched. I3 untrusted text is escaped (heading text, clause text, references). I4 rules from the base. I5 deterministic: counters not clocks; a `HashMap` may serve a lookup, never an iteration that reaches output. I6 every file stays listed; a tripped cap leaves the plain diff and a reason. I7 no network. P3 no verdicts: no label says better, worse, safe or approved. P4 attention is only added. P6 every claim traces to spans the reviewer can open. No `unsafe` in our crates.
- Test first: commit the failing test alone (RED stubs fail closed), then the code. Never weaken, skip, `#[ignore]` or delete a test; if an invariant looks wrong, stop and ask. Small commits, `git commit -s`, repo-local noreply identity. Every commit passes `cargo check --all-targets` (`git rebase -x 'cargo check --all-targets -q' main`).
- New dependencies need an explanation in the PR (what for, license, maintenance, build-time code). Each design decision gets a short ADR (from 0030). Rulings from R96 (next free), in `docs/adr/0018-m0b-rulings.md` in the PR that cites them. Review findings are F1, F2 (then G1, H1).
- File a GitHub issue for each gap or deferred finding; `BACKLOG.md` is for ideas.
- `schema_version` is 2 from M3.1, marked unstable until the M3.5 freeze PR. A new enum value is a bump (ADR 0028), so M3 bumps once and freezes at the end.
- The model JSON gains only: node kind `clause`, edge kinds `in_clause` (M3.1), `clause_matches` (M3.2), `names` (M3.4), reasons, flags and classes as the parts say. Appended ranks: node `clause` 4; edge `in_clause` 7, `clause_matches` 8, `names` 9 (existing ranks do not move).

## Review Focus

Resource exhaustion and hostile input, end to end:
1. Hostile Markdown: 1 MiB of nested quotes, lists and inline emphasis (174,765 levels), tables that fill cells (2.6 M nodes), link references, BOM, CRLF, a 2 MiB thread stack. Bounded work, no recursion of ours, the file listed with a reason.
2. Matching blow-up (M3.2): 100,000 identical or near-identical clauses, 50,000 headings, the same text 1,000 times.
3. A verdict in output (P3), and lexicon hits inside code spans, URLs, HTML or quotes (M3.3).
4. References (M3.4): `../` escapes, absolute paths, a YAML Taskfile that tricks the scan, symlinks; nothing executed; reference text escaped.
5. A hostile model to `check`: forged clauses, edges, classes, references, flags; counts before loops; the recompute.

## Decisions (each reversible; the PR bodies list them)

| Decision | Basis | Undo |
|---|---|---|
| JSON only, no subcommand | Owner will use the finished tool; M2 renders | Add a `clauses` subcommand |
| One bump to `schema_version` 2 in M3.1, unstable until M3.5 | Every part adds enum values | Bump per part |
| `comrak =1.4.0`, options: table, footnotes, front matter `---`, leave link-reference and footnote definitions; never `broken_link_callback`; autolink and heex off | Spike A | Drop M3 |
| Gate: file content kind `governance` and Markdown (`.md`, `.markdown`) | Spike C | Widen |
| Units: heading and block clauses (heading, paragraph, table row, code block, HTML block, link definition, front matter); list items and quotes are containers; sentences are spans, never nodes; M3.1 has no section nodes | Spike B | Sentences as nodes |
| A `clause` node exists only when its span meets a changed line of the same side; an `in_clause` edge (hunk to clause, `deterministic`, one span) connects it (added in this plan: the verifier requires every node to be used by an edge, and M3.1 has no matching yet) | P6 | Relax the used-by-an-edge rule for clauses |
| Per side: 512 KiB cap, length charged to `max_total_parse_bytes`, parse cancel at `len/64 + 1024` calls, walk stop at `4*len + 4096` nodes: each gives the existing reason `parse_budget_exceeded`. Clause caps: 20,000 clauses, 50,000 sentences, sum of clause range lengths at most 4 times the text: new reason `clause_budget_exceeded`. Model-wide: 20,000 clause nodes and 50,000 `in_clause` edges, then `graph.incomplete` codes `clause_nodes`, `clause_edges` | Spikes A and B | Raise |
| Heading text in a node is escaped, at most 256 source bytes and 1 KiB of escaped text per entry, each cut on a char boundary, with `heading_cut` true when any entry was cut; the id uses the full text. Every node repeats its headings, so the model also holds at most 8 MiB of JSON for what each node repeats or grows with its nesting (`path`, `path_bytes_hex`, `heading_path`, `heading_path_hex`, and the names in `containers`) summed over all clause nodes: past it the stage stops and `graph.incomplete` has `clause_bytes` | Output must be bounded: 20,000 nodes under six full headings would write about 180 MiB | Store full text |
| Correct the cancel number in ADR 0022 and issue #75 | Spike A | none |
| Sixth class `reversed`; `should` in the lexicon; `rule_with_code` flag design; references report `target_vanished` first | Spike C | see M3.3, M3.4 |

---

## M3.1: Markdown and clauses

Four tasks, one PR. Planned rulings R96 to R99: R96 clause units, ids and which clauses are nodes; R97 bounds and reasons; R98 JSON (node fields, `in_clause`, ranks, schema 2); R99 verifier `graph_clause`.

**Node JSON (M3.1).** `{ kind: "clause", id, path, path_bytes_hex, state, side, block_kind, containers, heading_path, heading_path_hex, heading_cut?, text_digest, span, byte_start, byte_len }`. `state` is `added` (head side) or `removed` (base side); M3.2 adds the paired states. `span` is `{ file, side, start, len }`, a 0-based line offset and count, as evidence spans. `id` is lowercase hex SHA-256 over the domain `cla1`, the path bytes, the side, the digests of the heading chain, the text digest and the occurrence index (the k-th clause with the same chain and text digest in document order), each part framed by a `u64` length. No line number or byte offset enters an id. `text_digest` is the SHA-256 of the normalized text (runs of white space collapsed to one space, trimmed; case kept). `block_kind` and `containers` are enums with `ALL` lists (`heading`, `paragraph`, `table_row`, `code_block`, `html_block`, `link_definition`, `front_matter`; containers `list_item`, `block_quote`, `footnote_definition`).

### Task 48: the comrak wrapper (`model/markdown.rs`)

**Files:** Create `crates/review-core/src/model/markdown.rs`; modify `crates/review-core/Cargo.toml`, `deny.toml`, `Cargo.lock`, `crates/review-core/src/model.rs` (module line). Spike A's prototype is at `/private/tmp/claude-501/s/263053970510/scratchpad/m3-spikes/a-work/` (`proto.rs`; read it, it is scratch code, rewrite it clean and tested).

**Interfaces:** Produces `parse_markdown(text: &str) -> Result<MdDoc, MdStop>` and `MdDoc { blocks: Vec<MdBlock>, calls: u64, nodes: u64 }`; `MdBlock { kind: BlockKind, containers: Vec<Container>, heading_path: Vec<HeadingRef>, range: Range<usize> }` where a range is bytes into `text` (trailing spaces trimmed, container prefixes stripped for the text of a block that sits in a quote or item) and `HeadingRef` is the byte range of the heading text; `MdStop` is `SideTooLarge | Cancelled | NodeBudget`. `pub(crate) const MAX_MARKDOWN_SIDE_BYTES: usize = 512 * 1024`.

- [ ] **Step 1 (RED):** tests, with a stub that fails closed: options (front matter parsed, link definitions and footnote definitions kept in place, autolink off); positions to byte ranges for the eight quirks of spike A section 5 (trailing spaces, multi-line block in a container with `> ` prefixes, setext underline, missing table cell with an inverted position, table delimiter row, BOM, document end `N:0`, empty file), a CRLF file, a file with tabs, non-ASCII headings, headings in quotes and lists, `#` in fenced code; every range slices with `get` and lands on char boundaries (a property test over the repo's own Markdown); heading path by level; cancel at `len/64 + 1024` on the 70-calls-per-KiB table input at 1 MiB returns `Cancelled` (and a real document needs at most 4.1 calls per KiB); `>` x 1,048,576 is refused by the side cap and, at 512 KiB, parses and walks on a 2 MiB thread and on a 256 KiB thread in a debug build (R60); the node stop; two runs give equal output.
- [ ] **Step 2:** `comrak =1.4.0` (`default-features = false`), `unicode-segmentation` is added in Task 49. `deny.toml` gets `BSD-2-Clause` and `Unicode-DFS-2016` with a comment on the crate that needs each. Implement `parse_markdown` with `try_parse_document` and a call-counting cancel, an iterative walk (`traverse()`), a heading stack in a `Vec`. `task deny` must pass; report the package list added (spike A says 15) and the clean build delta.
- [ ] **Step 3:** `task ci`, `task privacy`, per-commit build check. Mutations: no cancel, recursive walk (the 256 KiB test fails), range not trimmed, BOM not counted, each fails a named test.

### Task 49: sentences and clauses (`model/clauses.rs`, `model/sentences.rs`)

**Interfaces:** Consumes Task 48. Produces `clauses_of(text: &str, doc: &MdDoc) -> Result<Clauses, ClauseStop>` with `Clauses { items: Vec<Clause> }`, `Clause { block: usize, kind, containers, heading_chain: Vec<[u8; 32]>, heading_text: Vec<HeadingText>, text_digest: [u8; 32], occurrence: u32, range: Range<usize>, lines: (u32 start, u32 len) }`, `ClauseStop::Budget` (clause, sentence or range-sum cap), `pub(crate) fn clause_id(path: &[u8], side: Side, c: &Clause) -> String`, and `pub(crate) fn sentences(text: &str) -> Vec<Range<usize>>`. Constants `MAX_CLAUSES = 20_000`, `MAX_SENTENCES = 50_000`.

- [ ] **Step 1 (RED):** the 40 prose cases of spike A section 6 as a table-driven test (the rule that fired in the test name: soft breaks become spaces, inline code masked, short abbreviation list joins, closing `**` stays), spike A's note that `ms.` is not in the list; counts: a document with N paragraphs, tables, lists gives the clause list of spike B Q1 (list items are containers, a list item's own text excludes nested containers, a heading in a quote is a clause); ids stable under moving a clause, under an edit above it, under CRLF versus LF (the normalized digest ignores white space, so the id is equal); duplicates get occurrence 0, 1, 2; the three caps (20,001 paragraphs, 50,001 sentences, a nested quote that repeats text past 4 times the length) return `Budget` and the work is linear (a counter test, no clock); heading text over 256 bytes is cut with the flag and the id still depends on the full text.
- [ ] **Step 2:** implement. `unicode-segmentation 1.14.0` with `split_sentence_bound_indices()` plus the four-rule post-pass; the abbreviation list is a documented constant. No `HashMap` iteration reaches output.
- [ ] **Step 3:** `task ci`, `task privacy`, build check; mutations (a cap off, the post-pass off, occurrence index off).

### Task 50: the stage, the model and the fixtures

**Files:** modify `model/builder.rs`, `model.rs`, `model/graph.rs` (NodeKind, EdgeKind, ranks, `ALL` lists, `Edge::new` provenance table), `model/not_analyzed.rs` and `Reason` (`clause_budget_exceeded`), `schema.rs` tests, `SCHEMA_VERSION` 2; create `model/clause_stage.rs`; testkit scenarios `governance_clauses` and `hostile_markdown` (registered in both registries).

- [ ] **Step 1 (RED):** tests: a scenario where a governance doc has a modified paragraph, an added section, a removed table row, a deleted file and a renamed file gives `clause` nodes with states `added` and `removed`, each with one `in_clause` edge from its hunk (spans meet the hunk range on that side); an unchanged clause has no node; a non-governance `.md` and a governance non-Markdown file have none; a CRLF and a BOM file; each cap gives the file its reason and still its hunks (I6), the aggregate `max_total_parse_bytes` is charged with the length of each side and shared with tree-sitter (R56), a spent budget gives later files `parse_budget_exceeded`; the model-wide node and edge caps give `graph.incomplete` codes; byte-identical JSON across two processes; `schema_version` is 2 in every snapshot (only that line and the new nodes, edges and the `cli__governance_clauses` snapshot change); the schema snapshot and the closed-schema conformance test cover the new types; every variant of the new enums validates.
- [ ] **Step 2:** the stage after `governs` and before cohorts: for each changed governance Markdown file read base and head blobs by the existing blob path, run Tasks 48 and 49 per side, find clauses whose span meets a hunk range of that side, emit nodes and edges, sort, apply caps. `analyzer_version` changes (build.rs hashes `src/`). New enum values get `ALL` entries and schema attributes as ADR 0028 says.
- [ ] **Step 3:** `task ci`, `task privacy`, per-commit check; read every snapshot diff line by line and report it.

### Task 51: the verifier, ADR 0030, rulings, issues, review, PR

- [ ] **Step 1 (RED, then GREEN):** `graph_clause` (R99) in `verify/graph_checks.rs`, run after the other model-only checks, counts first: clause nodes at most the cap, edges at most the cap; per node the fields fit (ids 64 lowercase hex, `path_bytes_hex` bounded before decode, path equals the escape of its bytes, heading arrays equal in length and at most 6, each entry bounded, hex decodes to the text, `block_kind` and containers are known, `span.file` indexes a file of content kind governance whose language is Markdown, the span lies in the file's lines on its side, `byte_start + byte_len` fits the blob size where known, `state` fits the side, `text_digest` is 64 hex); each node has at least one `in_clause` edge (one for each hunk its span meets, so a clause that spans two hunks has two); each edge goes from an existing hunk to an existing clause, the hunk is in the file of the clause and its range on that side meets the span, provenance `deterministic`, one evidence span equal to the node's span; ids unique and recomputable from the parts; sorted. The recompute rebuilds the stage and compares whole. One forged-model test per rule, a mutation table.
- [ ] **Step 2:** ADR 0030 (decisions, R96 to R99 rows in ADR 0018, bounds table, "What a clause does not mean": no verdict, no meaning; Known limits each with an issue number). Corrections: ADR 0022 and issue #75 (cancel number, with the measured 70 calls per KiB), ADR 0004 note. Spec lines for nodes, edge, `schema_version` 2 and the new reason; `AGENTS.md` only if a rule changes. File the issues: spike limits, `strengthened` and `weakened` never fired on real data, re-nesting grouping, no outside governance corpus, sentence byte offsets, x86_64 and Linux timings, the `ms.` lesson, GHSA-7f8r rerun on each comrak bump, unchecked fuzzing of comrak input. Put the numbers into the ADR.
- [ ] **Step 3:** `task ci`, `task privacy`, per-commit check, `ssh -T -o BatchMode=yes git@github.com`. Opus review with the M3.1 Review Focus (inputs 1 and 5) plus the earlier lists; fix test first; a second Opus round when a fix touches code. PR `M3.1: governance clauses`; both hosted runners; merge locally with `--no-ff --signoff`; comment on #37 and #75; update memory.

---

## M3.2: Matching (addendum, 2026-12-30)

Written after M3.1 merged (PR #168, `main` ebc646d) from `docs/superpowers/spikes/2026-12-27-m3-b-matching.md` (its numbers hold; the prototype is `/private/tmp/claude-501/s/263053970510/scratchpad/m3-spikes/b-work/m3b/src/lib.rs`, 1,496 lines, scratch code to port clean). Three tasks, one PR. Planned rulings R103 to R106; ADR 0031.

**What it adds.** For each changed governance Markdown file, the clauses of both sides are paired by the passes of spike B, and each pair that touches a hunk becomes an edge `clause_matches` from the head clause to the base clause. A clause of a pair that no hunk meets is still a node, because an edge needs both ends.

**Decisions (mine; each reversible).**

| Decision | Why | Undo |
|---|---|---|
| Sections stay internal to the matcher (a section is the run of clauses under one heading; a heading is also a clause). No section nodes. | Spike B's section correspondence needs them, the output does not; heading clauses carry the heading text and their pairs show a renamed or moved heading | Add section nodes |
| Passes in the order of spike B: section subtree hash, exact blocks (same path, then unique), section correspondence (votes, path, children), duplicates, labels, token Dice at 0.5 inside corresponding sections then across through a rare-token index, then moves and reorders | Spike B | Drop a pass; each is one function |
| Measure: token-set Dice, threshold 0.5, one text-like kind class (paragraph, HTML, link definition, code), table rows only with table rows, front matter only with front matter | 2 of 59 read pairs wrong; a strict kind gate lost 20 of 112 | Change the constant |
| No sentence pass in M3.2 | 26 sentence pairs against 560 block moves; "moves before sentences" holds by construction; file as an issue | Add the pass (P3 of the spike) |
| An exact-text pass across the governance files of one model: a removed clause and an added clause with the same kind and text digest, unique on both sides, are paired with `via` `block_exact` and relation `moved` | Spike C: 1 in 10 removed modal sentences reappears in another file | Remove the pass |
| A node of a matched clause has state `modified`; an unmatched head clause stays `added` and an unmatched base clause `removed`. No new `DocState` value. `text_equal` and `relation` on the edge say the rest, so no state says "unchanged" (P3) | Fewer enum values; a re-wrap is `modified` with `text_equal` true | Add `moved` and `unchanged` states |
| A node needs an `in_clause` edge (it meets a hunk) or a `clause_matches` edge (it is an end of one). A partner node that meets no hunk has only the match edge. This amends the M3.1 rule | An edge needs both ends | Drop partner nodes and keep edges to nodes that meet a hunk only |
| `Edge` gets one optional field `matched` (`ClauseMatch`: `via`, `similarity_milli`, `text_equal`, `relation`, `ambiguous`). Edge kind `clause_matches` has rank 8. `via` is `section_exact`, `block_exact`, `label`, `block_similar`; `relation` is `in_place`, `moved`, `reordered`. Provenance is `deterministic` when the normalized text is equal (`similarity_milli` 1000) and `approximate` otherwise, and `Edge::new` refuses the other combinations. Evidence: one old span and one new span | One optional field keeps the schema simple | Flatten the fields on `Edge` |
| Work counters per file pair (64 Mi units) and per model (256 Mi), counted in the passes; a trip gives the file `clause_budget_exceeded`, no clause node on either side, and its plain hunks (I6) | Spike B; real maximum about 150,000 units | Raise the constants |
| A clause can match at most one clause; a base clause at most one head clause; ties by a total order (score descending, same section, position distance, ids) | Determinism (I5) | none |
| Re-parent grouping (#160) and renamed Markdown files (#91) are not built | Spike B measured neither | Build in a later part |

**Verifier.** `graph_match` checks, counts first: `clause_matches` edges at most the clause node count and at most 50,000; each edge goes from a head-side (`side` new) clause to a base-side (`side` old) clause of the same file pair or, for the exact cross-file pass, of two files; the fields are in range (`similarity_milli` 0 to 1000, equal to 1000 exactly when `text_equal` and provenance `deterministic`); one edge at most for each head clause and each base clause; the evidence spans equal the two node spans; every clause node has an `in_clause` or a `clause_matches` edge. The recompute rebuilds the stage and compares the whole model, so a forged pair, a missing pair or a wrong score is found there.

### Task 52: the matcher (`model/clause_match.rs`)

**Interfaces.** Consumes `Clauses` and the text of each side (Task 49) plus the section structure derived from `heading_chain` and the heading blocks. Produces `match_clauses(base: &SideInput, head: &SideInput, work: &mut Work) -> Result<Matching, MatchStop>`; `SideInput { clauses: &[Clause], text: &str, doc: &MdDoc }`; `Matching { pairs: Vec<Pair> }`; `Pair { base: usize, head: usize, via: Via, score_milli: u16, text_equal: bool, relation: Relation, ambiguous: bool }`; `Via` and `Relation` enums (serde and schema derives are Task 53's, plain enums here); `Work` is a counter with a limit (`MAX_FILE_PAIR_WORK = 64 << 20`, `MAX_MODEL_WORK = 256 << 20`) and `MatchStop::Budget`. A unit test fixture builds clauses from Markdown text.

- [ ] **Step 1 (RED):** tests with a stub that fails closed: each pass alone on a document pair built for it (section subtree equal and moved; exact same path; exact unique elsewhere; duplicates inside corresponding sections, `ambiguous` when paired by order; section correspondence by votes and by children when a heading is renamed; label pass on `**Lead-in.**` and a table row first cell; Dice at 0.5 and not at 0.49 on a built pair; cross-kind pairing of paragraph and HTML but not table row and paragraph; reorder by the longest increasing run; a moved paragraph is `moved`); the one-to-one rule; determinism (two runs; pairs sorted by head then base); the tie order; heading mutations (rename one heading, rename a parent, move a section); the work counter is linear: 30,000 identical sections and 100,000 identical clauses stay at the n log n bound by counters (spike B found two quadratic loops: a queue per hash fixes both); the cap trips with `MatchStop::Budget` at a lowered limit; no recursion (a 1,000-deep heading nesting is not possible in Markdown, but 6 levels with 20,000 siblings is); property test over the repo's own docs: matching a file against itself pairs every clause in place with score 1000, and a file against a copy with one paragraph edited has exactly one fuzzy pair.
- [ ] **Step 2:** port the matcher from the prototype, clean. Sorted vectors and `BTreeMap`; a `HashMap` only for lookups; a work tick in every loop whose bound is not the input length. Token sets as sorted `u64` hashes of lower-cased Unicode words (use `unicode-segmentation` words; above 128 distinct values the bottom-128 sketch of the prototype); Dice on the sorted sets.
- [ ] **Step 3:** mutations (each pass off, the threshold, the tie order, a queue turned into a scan, the counter not ticked), `task ci`, `task privacy`, per-commit build check.

### Task 53: the stage, the model and the fixtures

**Files.** `model/clause_stage.rs` (run the matcher per file; the cross-file pass; partner nodes; edges), `model/graph.rs` (`EdgeKind::ClauseMatches` rank 8, `ClauseMatch`, `ClauseVia`, `ClauseRelation` with `ALL` lists and tests in `schema.rs`, the `Edge::new` rules, the `provenance_allowed` table), `model/builder.rs` (model-wide work), testkit scenarios `clause_matches` (modified, reworded, moved, reordered, renamed heading, split paragraph, duplicate sentences; a cross-file move; a re-wrap only) and `hostile_clause_matching` (100,000 identical paragraphs, 20,000 siblings, the same paragraph 1,000 times, near-equal paragraphs; each inside the M3.1 caps), snapshots.

- [ ] **Step 1 (RED):** the scenario outcomes (exact pairs, `via`, `relation`, `similarity_milli`, `text_equal`), the node states (`modified`, `added`, `removed`), partner nodes without `in_clause` edges, a clause untouched by any hunk and unpaired has no node, no edge for an unchanged clause, the cross-file pass pairs only unique equal text and says `block_exact` and `moved`, the work caps give `clause_budget_exceeded` and keep hunks, `graph.incomplete` caps, determinism across processes, the schema snapshot and conformance (new enums validate), `Edge::new` refusals.
- [ ] **Step 2:** implement; no new `DocState`; update the M3.1 used-by-an-edge rule in the verifier stopgap only as far as Task 54 needs.
- [ ] **Step 3:** `task ci`, `task privacy`, per-commit check, read every snapshot diff.

### Task 54: verifier, ADR 0031, rulings, issues, review, PR

- [ ] **Step 1 (RED then GREEN):** `graph_match` as above with a forged-model test for each rule and a mutation table; the recompute covers pairs.
- [ ] **Step 2:** ADR 0031 (decisions, bounds table, "What a match does not mean": no word says the same meaning or better or worse; a miss shows as removed plus added, a false match as one modified pair of two unrelated clauses, and the first is the cheaper error, spike B), R103 to R106 in ADR 0018, spec lines, ADR 0030 amendments (the node rule), the issues (sentence pass, re-parent grouping, renamed Markdown files, containment measure, Linux and x86_64 timings of the matcher, #164 follow-up on `kind_changed`, the near-miss rate of 2.4 percent), comments on #37 and #91.
- [ ] **Step 3:** `task ci` on the final tip, `task privacy`, per-commit check, SSH or the HTTPS fallback, two Opus review rounds with the M3.2 Review Focus (items 1, 2 and 5), PR, both hosted runners, local merge, memory.

## M3.3 to M3.5 (outlines; each gets an addendum written after its own measurement, as M1 did)

- **M3.3 Lexicon and classes.** `model/lexicon.rs`, `docs/lexicon.md`, `LEXICON_VERSION` and `LEXICON_HASH` in the analyzer version, classes (`added`, `removed`, `strengthened`, `weakened`, `rescoped`, `reversed`) with rule ids, modal spans on both sides, confidence; a test keeps the doc equal to the table; a P3 wording test. Spec edit. ADR 0032.
- **M3.4 References and the flag.** `model/references.rs` (paths, ADR numbers, rulings, `task X` by a bounded fail-closed text scan, cargo aliases from `.cargo/config.toml` as TOML data; statuses `resolves`, `target_vanished`, `unresolved`, `not_checkable`), the `rule_with_code` flag and the `names` edge (rank 9). ADR 0033.
- **M3.5 Freeze and evidence.** Freeze `schema_version` 2 (ADR 0034, amend ADR 0028), snapshots on both platforms, `task corpus`, dogfood on this repo's own doc history (a SHA-1 copy), a whole-pipeline Opus review, the M3 stop report; then M2.
