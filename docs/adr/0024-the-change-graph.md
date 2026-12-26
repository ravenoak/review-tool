# ADR 0024: The change graph (nodes, edges, moved-from, same-edit-as, governs)

Status: Accepted, 2026-12-26 (M1.5a)

## Context
M1.4 left hunk relations inside the engine (`Relations`, not serialized) and said item moves belong to the M1.5 edge (ADR 0023). The spec lists six edge kinds for M1. The M1.5 spike (`docs/superpowers/spikes/2026-12-26-m1-5-graph.md`, macOS arm64, release builds, public data only) found three separate review surfaces, so M1.5 ships in three PRs. M1.5a, this ADR, emits `moved_from`, `same_edit_as`, `deviates_from` and `governs`. M1.5b adds changed symbols with `defines` and `uses` (issue #88). M1.5c adds `likely_covers` and `coverage` (issue #89). The rulings are R68 to R74 in ADR 0018. This ADR holds the detail.

An edge is a fact about two hunks, or about a doc and a hunk. No edge changes a hunk id, fingerprint, tier, flag or change kind (ADR 0013, P4), and nothing collapses.

## Options
Where the groups' edges point:
1. A clique per mechanical group. Rejected: a group of n hunks has n(n-1)/2 edges, and the components are the same as with a star.
2. A star to the member with the smallest hunk id. Chosen: n-1 edges.

Which docs govern a hunk:
1. The nearest `AGENTS.md` or `CLAUDE.md` only (what the spike measured). Rejected: Claude Code and Codex read every ancestor doc, so a reviewer who follows this repo's own `AGENTS.md` pair expects every edge.
2. Every ancestor doc, nearest first, at most 8 per hunk. Chosen.

How to find them (spike S6, fixtures with invented names):
1. One lookup from the root for each ancestor and name (as `Repo::find_file` is written). Rejected: 1,051,649 tree reads for one 1,024-deep path.
2. Scan the parent for each child directory. Rejected: 250 M entries scanned for a root with 100,000 subdirectories.
3. One top-down pass, one read for each distinct existing ancestor directory, docs and child directories found in the same scan. Chosen: 1,025 reads for the deep path, 501 for 249,000 files in 500 directories.

What `nodes` holds:
1. Hunk nodes and doc nodes. Rejected: it repeats every hunk.
2. Doc nodes only. Hunks are nodes by their `id`. Chosen. A node id is a SHA-256 under a domain tag and a hunk id is a different hash, so the two id spaces do not collide.

## Decision
- **No new hunk flag.** The spike proposed `graph_capped`, `governing_doc_changed` and `governing_doc_new`. A flag changes R61 eligibility, which is computed before the graph, and the spec puts the governance flag in M3. The graph states what it did not finish (`graph.incomplete`), and a doc node says whether its file changed (`state`).
- **Edges are facts, not labels.** R61 eligibility does not gate them. A `t0` or flagged hunk can have a `moved_from` edge, because the bytes are equal, and the edge collapses nothing.
- **petgraph waits for M1.6.** M1.5a builds sorted vectors. Components, SCCs and the topological order are M1.6.
- **Items of 2 lines or more only** (the M1.4 gate, R64). The spike found 24 of 91 crate pairs were 1-line items. Kept, with an issue (#93).
- **R68, shape, ids and order.** `Model` has three more fields after `hunks` and before `not_analyzed`, always present: `nodes`, `edges` and `graph { incomplete }`. A node is `{ kind, id, path, path_bytes_hex, state }`. `kind` is `doc`. `state` is `unchanged`, `modified` or `deleted`. The id is the lowercase hex SHA-256 over the domain `gov1` and then the path bytes, each part framed by its length as a little-endian `u64` (the ADR 0013 layout). No offset, line number or clock enters an id. Nodes sort by (kind, id), edges by (kind rank, `from`, `to`). The ranks are `moved_from` 0, `same_edit_as` 1, `deviates_from` 2, `governs` 3. `finish` sorts and drops exact duplicates. A `HashMap` serves lookups and never an iteration that reaches the output. `graph.incomplete` is sorted and has no repeats. Edges are not an input to any hunk id or fingerprint.
- **R69, edges.** An edge is `{ kind, from, to, provenance, evidence, evidence_total, scope }`. `scope` is written for `governs` only, as `directory` or `glob`. `provenance` is `deterministic`, `approximate` or `inferred`, has no default, and `Edge::new` is the only way to build an edge (the struct is `non_exhaustive`). `Edge::new` refuses `from == to`, a `scope` that does not fit the kind, and a provenance that `provenance_allowed` rejects. That one table serves the engine and the verifier: `moved_from`, `same_edit_as` and `governs` are `deterministic`, and `deviates_from` is `deterministic` or `approximate`. `inferred` is for M1.5b. Evidence is a list of spans `{ file, side, start, len }`: `file` indexes `files`, `side` is `old` or `new`, and `start` and `len` are a 0-based line offset and a line count, as for hunks. `evidence_total` is the exact number of evidence items before the cap of 32. A pair has at most one edge per kind.
- **R70, group edges.** In each mechanical group the representative is the member with the smallest hunk id, compared as bytes. Each other member gets `same_edit_as` from it to the representative, `deterministic`. Each deviant gets `deviates_from` to the representative, `deterministic`. Each weak deviant gets the same edge as `approximate`, so R66's low-priority bucket keeps its relation. Evidence is the hunk's own span and the representative's, and `evidence_total` is 2. A span is on the new side, or on the old side for a hunk with no new lines. A hunk has one role and never an edge to itself. A deviant is in no group, so it has no `same_edit_as`.
- **R71, item-level `moved_from`.** An item is a maximal run of root children that are zero or more decorations and then one definition (the M1.4 `Class`), in a side that parsed clean on its own (Rust or Python; the other side may be unparsed, missing or over a limit), on whole lines, at least 2 lines long. The items come from the facts the parse already extracts: no extra parse and no extra blob read. An item is removed if all its lines lie in the old range of one hunk, and added if they lie in the new range of one hunk. An item that a hunk edge cuts is a changed item, not a moved one. The key is (language, SHA-256 of the bytes with ASCII whitespace trimmed at both ends). A removed item pairs with an added item when the key occurs exactly once among all removed items of the model and exactly once among all added ones, across files and inside a file. Items of ineligible hunks count (R64's rule). There is one edge for each ordered (from-hunk, to-hunk), from the hunk of the removed item, and none when both are the same hunk. The evidence is the old span and then the new span of each item pair, in order of (old file, old start), at most 32 pairs and so at most 64 spans. The engine keeps at most `MAX_MOVE_ITEMS` items in file order. When it drops one, it emits no `moved_from` edge at all and `graph.incomplete` says `move_items`. No eligibility gate applies. The M1.4 `moved` label code is unchanged, and the label and the edges do not read each other.
- **R72, governs.** The rules tree is the tree of the rules commit (R41: the base, unless `--rules` names another). A doc is an entry of regular-file mode, not a symlink, a submodule or a tree, whose name is `AGENTS.md` or `CLAUDE.md` under the ASCII case fold and the `FOLDS_TO_ASCII` map of ADR 0021 (`agent`, U+017F and `.md` is `AGENTS.md`). The path keeps its exact bytes. For a hunk, the path is the file's new path, else its old path (R57). Every ancestor directory of it, the root included, that holds a doc governs it. The order is nearest directory first, then `AGENTS.md` before `CLAUDE.md`, then the docs that only a `[[governs]]` glob names. At most `MAX_DOCS_PER_HUNK` docs are kept for a hunk, and one that lost a doc adds `docs_per_hunk`. A hunk of the doc's own file (its old or new path) is not governed by it. One top-down pass reads each distinct existing ancestor directory of the changed paths, and of the `[[governs]]` docs, once. A directory is scanned for at most `MAX_DIR_ENTRIES` entries, and a cut adds `dir_entries`. Docs, child directories and `[[governs]]` docs come from the same scan, the nearest doc directory is inherited from the parent, and a tree is never trusted to be sorted. A `[[governs]]` entry whose `doc` is a regular file in the rules tree governs every changed path that matches one of its globs. When a doc governs by both, `directory` wins. A doc that exists only at head does not govern (I4). The edge runs from the doc node to the hunk, is `deterministic`, and has one span, the hunk's own. The doc node's `state` is `deleted` if a changed file has the doc path as its old path and status `deleted` or `renamed`, `modified` if one has it as old path with another status, else `unchanged`. A doc is a node only if an edge uses it. The rules tree may lie (R34): a directory entry whose object is not a tree, or is a tree that does not decode or cannot be read (a corrupt subtree in the rules commit, or in a base the diff never reads), gives no entries and no docs, an entry of file mode whose object is not a blob is no doc, and a `[[governs]]` doc behind either is not found. The model is still built, and `graph.incomplete` gets `bad_object`. The path to the rules config keeps failing closed.
- **R73, incomplete is visible.** When a bound cuts the graph, `graph.incomplete` names it: `bad_object`, `dir_entries`, `docs_per_hunk` or `move_items`. The edges that exist stay true. No hunk, node or edge is removed to make room.
- **R74, the verifier.** Seven codes, each with a test that fails without it (below).
- **The glob meter charges the `[[governs]]` globs (R44 note).** `classify_file` charges `(wildcards + 1) * (path_len + 1)` units for the `paths` globs of all `[[governs]]` entries, once for the path that names the file, with the `generated` globs and before the meter is tested. `FileClass.globs_ok` says the meter had room. A file the meter could not cover, and every later file, gets no `glob` edge, and `config.error` already says `glob_work_exceeded`, so the hunk is flagged and the verifier's recompute agrees. The cost is at most 9 units per glob (8 wildcards and one), and a config has at most 2,048 globs in all (ADR 0020). Undo: charge only the doc names at config load, as before. The `glob` edges then cost unmetered work.

## What an edge does not mean
- An edge is a relation of bytes or of path rules, not of meaning.
- `moved_from` says two spans have the same bytes once ASCII white space is trimmed. It does not say the behavior is the same: the same function in another module can resolve other names, and a coincidence of name and body is a false pair (the spike's twin rate is 8 percent at 1 line). The exactly-once rule removes twins inside the model, and nothing removes an unrelated coincidence.
- `same_edit_as` and `deviates_from` say two hunks removed and added the same text, or the same removed text and other added text. They do not say the edits are one intent.
- `governs` says a doc is in force over a path in the rules tree. It does not say the change obeys the doc, or that the doc is current. `scope` `glob` says only that a config glob matched.
- A missing edge is not proof of absence. When `graph.incomplete` is not empty, an empty or short edge list may be a cut, and a reader must not take it as "none exist". With an empty `graph.incomplete`, a missing edge means the engine's rule did not fire. A twin in a file that was not parsed is invisible (below).
- An edge does not rank, hide or collapse anything. The M1.4 labels still stand apart from it.

## Bounds
| Bound | Value | Reason |
|---|---|---|
| `MAX_MOVE_ITEMS` | 100,000 items per model, in file order | Real models have 9 to 191 item pairs (ADR 0023, spike S4). The cap bounds the pairing sort and the memory (about 5 MB for one copy, at 52 bytes an item). It is a round bound, not a measured limit. A hostile test with 150,000 items stops at it. |
| `MAX_EVIDENCE_ITEMS` | 32 item pairs per edge (64 spans) | The largest real hunk pair held 53 pairs and the mean was 11.4 (S4). `evidence_total` stays exact. |
| `MAX_DOCS_PER_HUNK` | 8 | A real chain is a few docs: this repo has two levels. Eight is four levels with both names. It bounds edges per hunk from `governs`. |
| `MAX_DIR_ENTRIES` | 65,536 entries scanned per directory | A scan of 249,003 entries took 7 ms (S6), so the cap is no time limit. It bounds a directory that a hostile base tree makes huge, and no real directory with docs is near it. |
| Tree reads | one per distinct existing ancestor directory, at most `max_changed_files` | A 1,024-deep path reads 1,025 trees. Tested with a read counter. |
| Verifier: edges | hunks times 9, plus the item pairs the old lines allow (at most 50,000) | Counts are read before any walk, from the hunks of the model (step 1 bounded them), not from `max_hunks`: that counts line hunks only, and a hunk of no lines can have 8 `governs` edges (review F3). A hunk has at most one group edge from it and at most 8 `governs` edges to it. A `moved_from` edge has an item pair, an item has 2 lines or more and lies in the old range of its `from` hunk, so the moves are at most half the old lines. |
| Verifier: spans | 64 for each edge (twice the 32 pairs) | Same reason as the evidence cap. |
| Verifier: item pairs | 50,000 in all (`MAX_MOVE_ITEMS` over 2) | Each pair spends two kept items, so a model with more pairs lies. `graph_move_bytes` reads at most this many spans. |
| Verifier: nodes | no more than edges | A doc is a node only if an edge uses it. |
| Verifier: `incomplete` | at most 4 entries, from the known set | The four codes above. |

## The verifier
`check_graph` reads the model alone, after the path and `not_analyzed` checks and before any blob is read, and reads every count before the list it measures. `check_move_bytes` runs after step 4 and reads the blobs. `first_difference` names `nodes`, `edges` and `graph`, so a recompute failure on the graph no longer reads `not_analyzed`.
- `graph_order`: nodes and edges strictly sorted (so no duplicate), `graph.incomplete` strictly sorted and from the known set.
- `graph_endpoint`: `governs` runs from a doc node, the other kinds from a hunk, every `to` is a hunk, and `scope` is present on `governs` only.
- `graph_self_edge`: `from == to`.
- `graph_provenance`: `provenance_allowed`.
- `graph_span`: the edge, span and item-pair caps above, at least one span, an even count for `moved_from`, `evidence_total` at least the item count, the file index in range, the side exists for the file, and each span inside its hunk on its side. A `moved_from` old span is in the `from` hunk, the new span is in the `to` hunk, and each has 2 lines or more. Other kinds lie in either hunk. A sum that overflows is outside.
- `graph_doc`: a node is used by an edge, its id is the hash of its path bytes, its text is the escape of those bytes, and its `state` follows the `files` list.
- `graph_move_bytes`: the old and new span of each item pair hash equal once trimmed, from the blobs. A side whose blob is not reachable (a symlink, a submodule, a lying entry, a blob over `max_blob_bytes`) is skipped with its pair.

The recompute alone checks whether an edge or a node should exist, and `graph.incomplete`: a removed edge, an added edge and a changed `incomplete` each fail it (the engine's own build is the oracle). The spike showed that a missing `governs` edge can be checked independently from the rules tree. That is not built (issue #92).

## Known limits
- **Renames and moved docs (#91).** A hunk takes its new path. A file renamed to another directory is governed by the docs of the new directory only. A doc that is itself renamed shows as `deleted` at its base path, and its head path does not govern (I4).
- **1-line items (#93).** A one-line `const`, `type` or `fn` that moves has no edge. The gate is one constant.
- **A missing `governs` edge is checked by the recompute only (#92).** No independent code exists for it.
- **A twin in an unparsed file (#85).** A twin of a moved item in a generated file, a lockfile, a side that does not parse or one over the parse budget is not an item, so it does not count for the exactly-once rule. A side that parsed clean counts even when the other side of its file did not (review F4); the test `a_twin_in_a_file_over_the_parse_cap_is_invisible_and_the_edge_stays` pins the rest. An item can have such a twin and still get an edge. The edge stays a statement about bytes.
- **The cut and the rule.** After `move_items` no `moved_from` edge exists. The exactly-once rule over the kept items alone (a prefix in file order) can pair two items that have a twin among the dropped ones, and the dropped items were never counted, so the engine cannot tell which pairs are false. The first version kept the pairs among the kept items and said only `move_items` (found in review, F4). The other edges are not affected.
- **Only ASCII and the mapped characters fold.** `agent` with U+017F matches, a general Unicode case fold does not. The same map serves the tier and the content kind (ADR 0021).
- **Hunk label and item edges are independent (#80).** A whole-hunk `moved` label and a `moved_from` edge both exist for the same move, and neither reads the other. A reader can see a label without an edge (an item cut by a hunk edge, a 1-line item) and an edge without a label (items inside a larger hunk).
- **Linux, x86_64 and debug-build timings of the graph code are not measured (#90).** The spike numbers are macOS arm64 release builds.
- **`Repo::read_dir_entries` has no caller in the engine.** The governs pass uses the internal `scan_tree`. The method is public, tested, and fails closed on a directory that names a non-tree.

## Consequences
The model gains three fields, so `analyzer_version` changes and every CLI snapshot gains `nodes`, `edges` and `graph`. Nine CLI snapshots changed: six by those three keys only, and three also gained edges (`moved_items`, `mechanical_group_with_deviant`) or edges and a node (`governance_and_config_change`). The cost of a model is one more pass over the facts the parse already holds, one tree read for each distinct ancestor directory, and one more verifier pass over the edges.

Risks:
- A `governs` edge can read as "this change follows that doc". The section above says it does not.
- The uncalibrated numbers (32, 8, 100,000) are bounds and not measured optima.
- The doc scan reads the rules tree for every model. `check` builds the model twice, so it reads it twice.

## Undo
Stop emitting `nodes`, `edges` and `graph`, drop the seven codes and the `first_difference` branches, and restore the M1.4 `Relations` that were never serialized. Each decision names its own undo above (emit hunk nodes, add the flags in M3, set the item gate to 1 line, charge only the doc names).
