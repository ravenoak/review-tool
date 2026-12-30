# ADR 0030: Clauses of governance Markdown (M3.1)

Status: Accepted, 2026-12-29 (M3.1)

## Context
M3 shows a change to a rules document by its clauses, not by its lines (spec, M3). The first part, M3.1, reads the Markdown and says which clauses a diff touches. Matching (M3.2), wording classes (M3.3) and references (M3.4) build on it. Three spikes on public data fix the numbers: `docs/superpowers/spikes/2026-12-27-m3-a-crates.md` (the parser and its bounds), `-b-matching.md` (units and matching), `-c-lexicon.md` (classes and references).

The input is hostile. A Markdown file in a change can be one megabyte of nested quotes or a table that makes 2.6 million nodes. The parser is a new dependency with a history of quadratic-time advisories. So the design question is what is read, with what bounds, and what a reviewer may conclude from the output.

## Options
The parser:
1. A hand-written splitter on blank lines and `#`. Rejected. It cannot tell a table row from a paragraph, a code fence from a heading, or a lazy quote line, and it has no source positions to check.
2. `comrak =1.4.0` with `default-features = false`. Chosen. It gives a tree with source positions. Spike A: 14 new packages (15 with `unicode-segmentation`), one build script, one proc macro, no `unsafe` in our code, about +9 s of CPU for a clean debug build of `review-core` (+15 percent).
3. `pulldown-cmark`. Not measured. comrak is the crate the spec names.

The unit of a clause:
1. Sentences. Rejected as nodes (kept as evidence spans): spike B found 26 sentence moves against 560 block moves over 2,055 file pairs.
2. Blocks, with list items and quotes as containers. Chosen.
3. Sections only. Rejected. A section holds many rules, and a diff would flag all of them.

Which files:
1. All Markdown. Rejected. Spike C: in governance documents 11 of 12 `added` modal reads were right, in changelogs, man pages and READMEs 3 of 14.
2. Files of content kind `governance` (ADR 0021) whose display path ends `.md` or `.markdown`. Chosen. The display path is the new path, or the old path for a deleted file, and it is the gate for both sides: a file renamed from `a.txt` to `a.md` has clauses on both sides, and one renamed from `a.md` to `a.txt` has none. The verifier tests the display path of the file of the span, not the path of the node.

How a clause reaches the model:
1. Every clause of a changed file. Rejected. It lists clauses the diff did not touch.
2. A clause whose lines meet a changed line of its side. Chosen. Each node has an `in_clause` edge from the hunk it meets, so a reviewer can open it (P6), and the verifier can require that every node is used.

## Decision
- **Parser options** (R96). `table`, `footnotes`, `front_matter_delimiter = Some("---")`, `leave_link_reference_definitions`, `leave_footnote_definitions`. Everything else at the default: autolink and heex are off, and `broken_link_callback` is never set. We never render or format. Without the last three a hidden link definition, a wrong heading path for footnotes and front matter read as a rule and a heading would result.
- **Walk** (R96). Iterative (`traverse()`), a heading stack in a `Vec`, no recursion over comrak nodes. A debug test parses and walks 500,000 nested quotes on 256 KiB and 2 MiB stacks (R60). Ranges are bytes into the source, from 1-based line and byte column with the eight quirks of spike A section 5, and slicing always uses `get`.
- **Clauses** (R96). Heading, paragraph, table row (the delimiter row is dropped by position and shape), code block, HTML block, link definition and front matter. A list item is a container and its own text excludes nested containers. Container prefixes are stripped from later lines before hashing and before sentence splitting. Sentences (`unicode-segmentation 1.14.0` plus a four-rule post-pass) are counted for the cap and are not nodes yet.
- **Containers** (R101, review F1). The containers around a block are stored once, as a parent-linked arena in the parsed side (`MdDoc::chains`), one node for each container the walk sees open, with its depth, its number of quotes and the JSON bytes of the names of its chain. A block and a clause hold a four-byte handle. The depth, the quote count (the `>` marks the text cut strips) and the byte cost are read in O(1), and the names are copied (`MdDoc::containers`) only for a node that is made, after the byte budget has taken its cost from the chain. Before this, each block, each clause and each node held a copy of the whole stack: a lazy continuation line under D quotes is a block D deep, so D quotes and N lines held D * N names (D=20,000 and N=20,000, 160 KB: 400 million names and 900 MB). No bound of the table stopped it, because the ranges are short. Undo: put the vector back in the three types, and the table above no longer holds for deep quotes.
- **Ids** (R96). SHA-256 over the domain `cla1`, the path bytes, the side, the digests of the heading chain, the text digest and an occurrence index (the k-th clause with the same chain and text digest in document order), each part framed by a `u64` length. No line number and no byte offset. The text digest is over text with white space collapsed to one space. The id has no kind and no container (#164).
- **Bounds** (R97).

  | Bound | Value | Gives |
  |---|---|---|
  | Bytes of a Markdown side | 512 KiB (`MAX_MARKDOWN_SIDE_BYTES`) | `parse_budget_exceeded` |
  | Charge to `max_total_parse_bytes` | the length of each side, in file order, the counter and the spent flag of tree-sitter (R56); every path is charged, with no pair cache (#166) | `parse_budget_exceeded` for a later file |
  | Parse cancel | `len/64 + 1024` calls of the cancel callback | `parse_budget_exceeded` |
  | Nodes seen by the walk | `4 * len + 4096` | `parse_budget_exceeded` |
  | Clauses per side | 20,000 | `clause_budget_exceeded` |
  | Sentences per side | 50,000 | `clause_budget_exceeded` |
  | Sum of clause range lengths | 4 times the text | `clause_budget_exceeded` |
  | Clause nodes per model | 20,000 | `graph.incomplete`: `clause_nodes` |
  | `in_clause` edges per model | 50,000 | `graph.incomplete`: `clause_edges` |
  | JSON bytes of `path`, `path_bytes_hex`, headings and `containers`, over all clause nodes | 8 MiB | `graph.incomplete`: `clause_bytes` |
  | Heading text in a node | 256 source bytes and 1 KiB escaped, at most 6 headings | `heading_cut` is `true` |

  A file that trips a bound keeps its plain hunks and is listed with its reason (I6, P4). It has no clause node on either side. The cancel number of ADR 0022 and issue #75 (`len/16 + 1024`, "at most 20 calls per KiB") was wrong twice: `>` repeated needs 32 calls per KiB, and a table with a 3-column header and rows of `x` needs 70, so `len/16 + 1024` lets that table run to 66,560 calls and 548 MiB before it cancels. Real documents need at most 4.1 calls per KiB, so `len/64 + 1024` (17,408 calls at 1 MiB) leaves a factor of 10 and stops that table at call 17,409. The cancel runs between comrak steps only (upstream 886), so it is best-effort inside one step. The side cap bounds that step (#157).
- **Model** (R98). Node kind `clause` (rank 4) with `side`, `block_kind`, `containers`, `heading_path`, `heading_path_hex`, optional `heading_cut`, `text_digest`, `span`, `byte_start` and `byte_len`. State `removed` (base side) or `added` (head side); M3.2 adds paired states. Edge kind `in_clause` (rank 7), from a hunk to a clause, `deterministic`, with one evidence span equal to the span of the node. A clause that meets two hunks has two edges. An empty range meets nothing. New reason `clause_budget_exceeded`. `schema_version` is 2.
- **Schema version** (R98). Adding enum values bumps the version (ADR 0028, R93), and M3 adds a node kind, edge kinds, reasons and flags in four parts. So M3.1 sets `schema_version` 2 and the version stays unstable until M3.5, which freezes it. Nobody outside this repo reads version 1. Until M3.5 the README, `crates/review-core/AGENTS.md` and the `schema --help` text say so, except that the help text is changed at the freeze (it is a snapshot).
- **Verifier** (R99, R102). `graph_clause`, run with the model-only graph checks, counts first: clause nodes, `in_clause` edges and the sum of `node_bytes` are bounded before any hex is decoded or any hash is made. Per node: id and digest shapes, `path` equals the escape of its bytes, heading arrays equal in length and each entry the text the stage would show for its bytes, `heading_cut` possible, `state` fits `side`, the span names a governance file with the same path on its side, whose display path is Markdown, and the blob read shows the span is the lines of the bytes. Per edge: from a hunk of the same file, to a clause, `deterministic`, one span equal to the node's, and the hunk's range meets it by the stage's own rule (`meeting`). Every clause node has an edge. The recompute rebuilds the stage and compares the whole model, so a forged id, a digest, a state, an omitted clause or an extra clause is found there. The verifier does not claim to recompute an id from the model alone.
- **Test threads** (R100). `task test` runs `cargo test` with `RUST_TEST_THREADS=4`, as a hosted runner does. On a ten-core machine the default ran ten heavy debug tests at once, and two time-limited scale tests missed their 60 s limit by load alone (#156). No test changed.

## What a clause does not mean (P3)
A clause node says that a span of a rules file is touched by a hunk, and where. It does not say that the rule changed, got stronger, or is equivalent to another. `added` and `removed` name the side of the clause, not a judgement. M3.2 to M3.4 add facts (matches, words, references) with the rule that produced each, and none of them says better, worse, safe or approved.

## Consequences
- `review-core` gains `comrak` and `unicode-segmentation`. `deny.toml` allows `BSD-2-Clause` (comrak) and `Unicode-DFS-2016` (finl_unicode). `Cargo.lock` gains 15 packages, with 1 build script (comrak, pure Rust) and 1 proc macro (`fearless_simd_macros`). `fearless_simd` picks SIMD at run time: the digest of a parse was equal with SIMD forced off and across 3 processes on macOS, and the M1.7 snapshots check it on the CI machines. x86_64 and Linux times are not measured (#158).
- The pin is `=1.4.0`. comrak had three quadratic or crash advisories since 2026-09 (GHSA-xg9p, GHSA-7f8r, GHSA-j7hq). On every bump the hostile matrix (42 inputs at 512 KiB, counters only) is rerun by the tests, and the advisory list is read (#157).
- Known limits, each with an issue: sentence offsets are not source offsets (#162); text normalization and sentence splitting (#163); an id has no kind or container (#164); a bad position is reported as a spent budget (#165); no pair cache in the budget (#166); the wall-clock guard of two old tests (#156); no governance corpus from other projects (#161); the lexicon classes `strengthened` and `weakened` have not fired on real data (#159); re-nesting marks sections moved (#160).
- A clause of an unchanged file, or one that no hunk meets, has no node. M3.2 amends this (ADR 0031, R104): a clause that no hunk meets also has a node when it is the partner of a matched clause, and then it has a `clause_matches` edge and no `in_clause` edge. A missing node is not proof that nothing changed: `clause_budget_exceeded` and `parse_budget_exceeded` in `not_analyzed` say the engine did not finish that file.

## Undo
Remove the stage call and the modules, and the node kind, edge kind and reason; set `schema_version` back to 1 (nobody reads 2). Drop the two dependencies and the two license entries. Each ruling names its own undo in ADR 0018.
