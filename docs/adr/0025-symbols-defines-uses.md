# ADR 0025: Changed symbols, `defines` and `uses`

Status: Accepted, 2026-12-26 (M1.5b)

## Context
M1.5a built the graph skeleton: hunk-to-hunk edges and `governs` (ADR 0024). The spec lists `defines` and `uses` as the next edge kinds, and says a reviewer should see what a change reaches: the functions it changes, and the code that calls them. The M1.5b spike (`docs/superpowers/spikes/2026-12-26-m1-5b-uses.md`, macOS arm64, release builds, public data only, issue #88) measured the cost and the quality of a name scan. This ADR holds the decisions and the rulings R75 to R81 (rows in ADR 0018). The plan's "as built" notes record where the build differs from the plan, and the differences are in the sections below.

An edge is a relation of names and of line ranges, not of meaning. No edge changes a hunk id, fingerprint, tier, flag or change kind (ADR 0013, P4), and nothing collapses.

What the spike found, in short. A walk that finds every occurrence of the changed names costs 16 to 22 ms/MiB, about 5 percent of a parse. The byte prefilter lost no hit in 48,153 rejected files. Edge quality is weak: of 229,312 Rust hits, 9.6 percent qualify as `approximate`, 27.2 percent as `inferred` and 63.3 percent give no edge (comments, strings, definition names, locals). For Python the shares are 0.8, 32.2 and 67.0 percent. Most edges are `inferred`, and that is the honest answer for a walk that cannot resolve names. These numbers come from the spike's rules and one reviewer (issue #98).

## Options
How to find definitions and uses:
1. The tree-sitter `TAGS_QUERY`. Rejected: it costs twice a definition walk and found 16.8 percent (Rust) and 42.7 percent (Python) of the uses.
2. One iterative `TreeCursor` walk in the `parse_with` closure that already runs `facts::extract`. Chosen: definitions, identifier leaves and the enclosing definition come out of one pass, with no second parse (R62) and no query bounds to set.

How to find the enclosing definition of a use:
1. Sorted ranges with parent links and a binary search. Rejected: 2.9 s on 30,000 nested modules plus 30,000 top-level uses.
2. A stack of open definitions `(end_byte, ordinal)`, popped when `end <= node.start_byte`. Chosen: 29 ms on the same input, and the walk never calls `Node::parent()`.

How to look up a name:
1. A hash set. Rejected: a keyed hasher needs a random key, which breaks I5, and an unkeyed one can be flooded.
2. A sorted `Vec` of byte strings with a first-byte and length prefilter. Chosen: deterministic, within 4 ms/MiB of a hash at 10,000 names.

Where `uses` are searched:
1. Changed files only. Rejected: the callers a change can break are mostly not in the diff.
2. Changed files plus the unchanged Rust and Python files in the directories of the changed files, at the head. Chosen (option b of the M1.5 spike).
3. The whole head tree. Rejected: a Python tree holds hundreds of MiB, and a name in another directory is the less likely caller.

## Decision
- **Rust and Python only.** The two languages with a parser. A file of another language has no symbols and adds nothing to `graph.incomplete` (it has `unsupported_language`). Issue #101.
- **`uses` runs from the user to the used symbol.** `from` is the node of the innermost definition around the use, `to` is the changed symbol. M1.6 reverses the direction for the topological order (spec: defines before uses).
- **`defines` is `deterministic` where a hunk overlaps the symbol's own lines on a clean parse, and `approximate` where the symbol is tied by its header or by decoration.** The spec said both kinds are approximate. That sentence was written for a tag query that does not run. A range overlap on a clean parse is not a guess. The spec lines changed in this PR. Undo: mark every `defines` `approximate` (one table row).
- **`uses` is `approximate` or `inferred`, never `deterministic`.** `approximate` needs class `Path`, exactly one changed symbol of the name and exactly one definition of the name, with a kind that fits the position, among the definitions of the files that were read. Every other edge is `inferred`. Undo: edit one function. It changes a verifier-visible field, so it needs a spec change.
- **Names match by exact bytes.** No normalization (the spike measured the NFC, NFD and NFKC spellings missing on both the byte scan and the walk). See Known limits.
- **A hunk inside a method never links the enclosing class or module** (spike U4). A class-heavy Python change would otherwise link every use of the class to every method change.
- **The bound of 64 edges applies to `uses` only** (the maintainer's decision, recorded in the plan as R78 as built). A `defines` edge is bounded by the edge cap and the node caps, so a hunk that adds 100 functions has 100 `defines` edges. Undo: count `defines` in `graph_edge_count`.
- **Evidence spans point only into changed files.** A span's `file` indexes `files`, which lists changed files only. A use in an unchanged file has no span, and the edge says so by `evidence_total` being larger than `evidence.len()`.
- **No new hunk flag**, for the reason of ADR 0024. `graph.incomplete` says what the graph did not finish.

### R75, symbol facts
`symbols.rs` collects, from the tree of a side that parsed clean, in the closure of `Parsers::parse_with`:
- The definitions. A definition is a Rust `function_item`, `struct_item`, `enum_item`, `union_item`, `trait_item`, `type_item`, `const_item`, `static_item`, `macro_definition` or `mod_item` with a body, or a Python `function_definition` or `class_definition`. The name is the node's `name` field, with a Rust `r#` prefix removed. A definition with no name node, or a name over `MAX_NAME_BYTES`, is skipped and sets `symbols_names`. Python walks the whole tree (the M1.4 walk stopped at the root's children).
- The identifier leaves, as 16-byte records `{ hash, start, len, enclosing, class, pos }`. The hash is FNV-1a and only a filter: every hit is compared byte for byte.
- The class of each leaf from its kind, its parent's kind and field and its grandparent's kind, taken from a stack along the path, not from `parent()`. The table is pinned against each grammar's `node-types.json` by tests.

### R76, changed symbols
On a clean side, a changed symbol is a new-side definition that overlaps a new-side range of a hunk. The innermost definition wins. An enclosing one counts only when the hunk covers all its lines, touches its first line or touches the lines of its header. For a hunk with no new lines (a pure deletion), a definition counts when it contains the insertion point strictly inside. An old-side definition that overlaps an old-side range and whose (kind, name) is absent from the new side is a removed symbol. A rename is a removal and an addition. A hunk that overlaps no definition and lies before one, with only blank lines and decoration between, attaches to that definition (`via` `decoration`). Decoration is a line that begins with `//`, `/*`, `*/`, `#[` or `#![` (Rust), or `#` or `@` and a letter or `_` (Python). State is `added`, `removed` or `modified`. Overlap is on whole lines. The mapping is a merge walk over sorted rows, linear in hunks plus definitions plus output.

### R77, nodes and `defines`
`Node` gains `changed_symbol` and `affected_symbol`, with the fields `name`, `name_bytes_hex`, `symbol_kind`, `lang`, `side`, `start` and `len`. The JSON of a doc node does not change. `state` is `DocState` extended with `added` and `removed`. The id is the lowercase hex SHA-256 over the domain `sym1`, the language, the side, the path bytes, the symbol kind, the name bytes and the ordinal (four little-endian bytes), each part framed by its length (the ADR 0013 layout). The ordinal counts definitions of equal (kind, name) before it in the walk order of its side. No line, offset or clock enters an id, so a symbol keeps its id when code above it moves. A symbol is a node only if an edge uses it. `defines` runs from a hunk to a changed symbol it overlaps, with the hunk's own span as evidence, one edge for each pair. Edge kind ranks: `defines` 4, `uses` 5.

### R78, uses
N is the sorted list of names of changed symbols that have a node. With N empty the stage returns before any walk or read. An occurrence is a leaf whose bytes equal a name of N and whose class is not `NoEdge`. `NoEdge` is the name of a definition, a field or attribute that is not called, a keyword argument, a local binding, a lifetime or label, a generic parameter, and a module- or class-level binding. `Member` is a method or attribute call, `Path` is a call, type, import, path segment, impl target, decorator or macro call spelled as a name, and `Other` is the rest. A position (`Call`, `Type`, `Macro`, `Mention`) says what the use can name: a call to a Rust `struct` and a type position that names a `fn` give no edge. Every segment of a path is a `Mention`, because the walk cannot tell which segment is the callee.

A use belongs to the innermost definition around it. A decorator is outside the function it decorates, so a decorator on a method belongs to its class and one on a top-level function belongs to no definition and gives no edge. A Python class's base list belongs to the class. The braces of an f-string hold code, so `f"{tgt()}"` is a use. The text of an f-string and a Rust format capture are not.

An edge runs from the enclosing definition to each changed symbol of the name, at most `MAX_CANDIDATES_PER_USE` of them (the first 16 in id order whose kind fits the position, never the use's own definition, which is recursion). One edge for each (from, to) takes the best provenance of its sites. Evidence is one line for each site on the new side, at most `MAX_EVIDENCE_SITES`, with `evidence_total` exact. An enclosing definition that is not a changed symbol becomes an `affected_symbol` node, and only if an edge that survived the caps uses it. A use in the old side is never an edge, and the target of a removed symbol is its old name, so a caller that was not updated points at the removed symbol.

The caps, in order: (1) each definition keeps at most 64 `uses` edges out of it, then each changed symbol at most 64 into it, `approximate` first, then the other end's id (`uses_edges_per_node`); (2) the stage stops when the edges so far fill the room that `defines` left in `MAX_SYMBOL_EDGES` (`uses_edges`); (3) `cap_edges` is the one function for these bounds, shared by the engine and the tests; (4) at most 20,000 affected definitions are admitted while the stage runs (`symbols_nodes`). The work bound `MAX_USES_VISITS` counts groups (the uses of one name in one definition) and candidates, and past it the stage stops and says `uses_edges`.

### R79, unchanged files
The directories are the parents, in the head tree, of the new path of each changed file and of the old path of each deleted or renamed file, so a caller of a symbol that left with its file is found (a directory that is gone at the head is empty, and one that is both is listed once). The scan does not call `Repo::read_dir_entries`, which walks from the root on each call. It builds the `governs` trie over those paths and does one top-down pass, shallowest first, with one scan for each distinct tree object. A name that repeats in a directory is a malformed tree, whatever the kinds of the entries (blob, tree, symlink, submodule) and whether or not the scan wants the name: names compare by exact bytes, the model says `bad_object`, and one entry is kept, the same whatever the order of the tree: a blob before a tree before a symlink before a submodule, and among equal kinds the smallest object id. The `governs` pass of ADR 0024 does the same. Candidates are blob entries (not a symlink, a submodule or a tree) whose path is not the path of a changed file (except one that kept its content, below), whose language by path is Rust or Python, and whose path is at most `MAX_PATH_BYTES` (a longer one is not scanned and `uses_paths` says so). A changed path whose blob is the one it had (a mode change or an exact rename: equal blobs, and the same language by path at the old and the new path, because text that was not Rust or Python at the base is new code; a symlink that became a file is a type change and is not one) has the content it had and nothing else reads it, so it is scanned like an unchanged file: a twin definition in it counts for the `approximate` test, and a use in it is an edge (issue #103, closed). That holds when the file is not analyzed (binary, not UTF-8, over `max_blob_bytes`): the scan reports the gap with its usual code (`uses_unparsed`, `uses_bytes`), as for the same file untouched, and `not_analyzed` still lists it. A file with different blobs and no line hunks because it is binary or over a cap did change, and stays a changed path. While the directories are scanned, only the first `max_graph_read_files + 1` paths in byte order are kept, so memory does not follow the directories. `uses_files` is set when a further candidate exists.

Per candidate, in path order: size it from its header, skip it over `max_blob_bytes` (`uses_bytes`), count its bytes against `max_graph_read_bytes` (`uses_bytes`, and the first blob that would pass the cap ends the reads), read it, and run the prefilter. The prefilter looks up ASCII identifier runs in N and searches a non-ASCII name as a substring, under `4 * len + 1,024` steps (past that the answer is "a hit", so a file is never dropped for the bound). A file with no hit is dropped. Hit files are ordered by hits per byte, compared as `u128` products, then by path, and each is parsed under the M1.3 policy and charged to `max_total_parse_bytes`. One over 1 MiB gives `uses_parse_budget`, one that is not UTF-8 or does not parse clean gives `uses_unparsed`, and a file that does not fit the budget marks it spent, so every later one is refused too. The scan walk keeps every definition (the enclosing definitions, the ordinals and the candidate catalog need them) and only the identifiers that name something in N. An unchanged file adds no `files` entry. A blob that sits at many paths is read, prefiltered and parsed once, and each path still visits its groups under `MAX_USES_VISITS`. The output is a function of the head tree, N and the options (I5).

### R80, the verifier
Three new codes and four widened ones. See ADR 0017, Update of M1.5b, and below.

### R81, incomplete codes
13 new codes, so the known set has 17.

## Bounds
| Bound | Value | Reason |
|---|---|---|
| `MAX_NAME_BYTES` | 256 bytes per definition name | A name over it is skipped and sets `symbols_names`. A 1 MiB identifier must not become a node or a hash input. |
| `MAX_DEFS_PER_FILE` | 100,000 definitions per side | Bounds the sorted rows of one file. Past it the side has no symbols and `symbols_walk`. |
| `walk_cap(len)` | `3 * len + 4,096` nodes | The M1.4 walk cap. Past it the side has no symbols and `symbols_walk`. |
| `Options::max_index_records` | 2,000,000 identifier records per model | 16 bytes each, so 32 MB. The densest legal Rust input has an identifier every 2 bytes. Past it the index stops recording and sets `uses_records`. Serialized in `Options`, so it enters `analyzer_version`. |
| `MAX_LINKS`, `MAX_MODEL_LINKS` | 1,000,000 (hunk, definition) links per file, 2,000,000 per model | Bounds the output of the merge walk. Past either, `symbols_links`. |
| `MAX_SYMBOL_NODES` | 20,000 changed and 20,000 affected symbol nodes | Spike U4: a real model has up to 5,154 changed symbols. Past it, `symbols_nodes`. |
| `MAX_SYMBOL_EDGES` | 100,000 `defines` and `uses` edges in all, `defines` first | Bounds the edge list and the verifier. Past it, `symbols_links` for `defines` and `uses_edges` for `uses`. |
| `MAX_CANDIDATES_PER_USE` | 16 changed symbols per use | A name that 16 symbols share is not a precise edge. Past it, `uses_candidates`. The (model, name) pairs with more than 16 occurrences hold 82 percent (Rust) and 96 percent (Python) of the edge-candidate occurrences (spike U3), so this fires on common names by design. |
| `MAX_EDGES_PER_NODE_DIR` | 64 `uses` edges out of a node, 64 into a node | Spike U3. `defines` is not counted (decision above). Past it, `uses_edges_per_node`. |
| `MAX_EVIDENCE_SITES` | 32 spans per edge, exact `evidence_total` | The M1.5a cap of 32 items. |
| `MAX_USES_VISITS` | 2,000,000 groups and candidates per model | A blob at many paths shares its occurrences, but each path visits them. A round bound, not a measured limit. Past it, `uses_edges`. |
| `Options::max_graph_read_files` | 1,024 candidate files per model | Spike U5: no model had over 1,024 same-directory files (max 764). `uses_files`. |
| `Options::max_graph_read_bytes` | 64 MiB read and prefiltered per model | A read costs about 4 ms/MiB at worst against 300 to 360 ms/MiB for a parse (U5), so the parse budget is the real limit. `uses_bytes`. |
| `max_total_parse_bytes` (reused) | 8 MiB, shared with the changed files | The parse of hit files is charged to it. `uses_parse_budget`, `uses_unparsed`. |
| `MAX_PATH_BYTES` (reused) | 4,096 bytes for an unchanged candidate's path | A changed path may not be longer (R38), and the verifier bounds the hex of a node path before it decodes it. A longer candidate is skipped with `uses_paths`. |
| `MAX_DIR_ENTRIES` (reused), `MAX_SCAN_ENTRIES_TOTAL` | 65,536 entries in a directory, 1,048,576 in all (16 directories of the cap) | The shared tree pass of ADR 0024. The total also bounds the retained candidate names (about 70 MB). `dir_entries`. |
| Verifier: edges | the M1.5a cap, plus `min(symbol nodes * hunks, 100,000)` for `defines` and `min(symbol nodes * 64, 100,000)` for `uses` | Each count is read before the list it measures. |
| Verifier: symbol nodes | 20,000 of each kind, and `2 * 20,000 + 8 * hunks` nodes before any is counted | `graph_symbol`, `graph_doc`. |
| Verifier: name and path hex | 512 digits for a name, 8,192 bytes for a path (16,384 hex digits, twice `MAX_PATH_BYTES`), before any decode | A hostile model must not allocate by its own length. The bound is not `MAX_PATH_BYTES`: a doc node is named for its directory, so it can be 8 bytes longer than the longest changed path (#123, M1.7). A test node is bound tighter, to `MAX_PATH_BYTES` of path (ADR 0026). |
| Verifier: id search | 200,000 hashes in all | The ordinal is not in the node, so the check searches for it. The ids it did not reach are left to the recompute, and the model is not refused for it. |
| Verifier: text scan | 256 MiB in all | `graph_uses_text`. Past it the model is refused, because the check cannot say the spans are right. |

## What an edge does not mean
- A `defines` edge says a hunk overlaps the lines of a definition, or sits on its header or on the comment, attribute or decorator before it. It does not say the definition changed in behavior. A hunk that only reformats the body still overlaps it. `deterministic` says the range test is certain on a clean parse. It does not say the symbol is the one a reviewer cares about.
- A `defines` edge with `approximate` says the engine attached a hunk to the next definition by a text rule. A comment hunk that belongs to nothing may be tied to the wrong function. A line that begins like decoration inside a multi-line string is a known limit of that rule.
- A `uses` edge says a name that is spelled like the changed symbol appears inside the definition, in a position that can name it. It does not say the use resolves to that symbol. The walk matches exact bytes and does not read imports, scopes or types.
- `approximate` for `uses` says that exactly one changed symbol and one definition of that name were seen, among the files that were read. A definition in a file outside the read scope is invisible, so the edge can be wrong when another definition exists.
- `inferred` says the name matches and nothing more. Every method call, every macro token tree, every value use and every name with two or more candidates is `inferred`.
- Neither kind is a call graph. A missing `uses` edge is not proof that nothing calls the symbol. When `graph.incomplete` is not empty, an empty or short edge list may be a cut, and a reader must not take it as "none exist". With an empty `graph.incomplete`, a missing edge means the engine's rule did not fire, and the limits below say when that is not enough.
- A symbol node says a definition has this name, kind and line range on this side. It does not say two nodes with the same name are one function across files.
- No edge ranks, hides or collapses anything.

## Known limits
Each limit has an open issue, named by its number.
- **Names are exact bytes (#96).** NFC and NFD spellings are two names. Python folds identifiers to NFKC, so a use spelled in another normalization form is a missed edge. Both the prefilter and the walk miss it, so they agree.
- **Format captures (#95).** A Rust `"{name}"` in a format string is a use that the walk cannot see. No edge. The prefilter keeps the file, and the walk misses the capture.
- **Names built by macro expansion (#97).** `paste` and `concat_idents` build a name from pieces. review-tool never expands a macro (I2), so no edge. A use inside a macro token tree is seen and is `inferred`.
- **Shadowing by locals (#100).** A local that is named like a changed function gives no edge at its binding, and a later read of it is `inferred` at most. Spike U3 measured 7 percent of Rust hits as a read of a name that is also bound locally. The engine does not check scopes, so some reads that are not uses stay `inferred`. The fixture `symbols` has one.
- **A decorator on a top-level function gives no edge.** The decorator is outside the function it decorates, so it belongs to no definition, and a use outside every definition has no node to start from. A decorator on a method belongs to its class (#104).
- **Dynamic access.** `getattr(obj, "name")`, `obj.__dict__`, a name in a string, and any dispatch by value give no edge (#105).
- **Definitions outside the read scope.** The unchanged files read are those in the directories of the changed files, at the head, under the file, byte and parse caps. A second definition of a name that lives elsewhere is not seen, so an `approximate` edge may have a twin the engine did not count. A caller in another directory is not found (#106).
- **A popular name fills the edge room (#109).** The edges of a name that many definitions use can take the room the caps leave, so the stage stops and says `uses_edges` before the edges of the other names. Deferred. The edges in the list stay true, and the cut is said.
- **A changed file whose content changed and that is not analyzed (binary, over a size cap, not UTF-8 or a parse error) is not scanned as a caller.** Its reason is in `not_analyzed` and not in `graph.incomplete`. A file with the same blob on both sides (a mode change, an exact rename) that is not analyzed is scanned like an untouched one, so `uses_unparsed` or `uses_bytes` says the gap.
- **One reviewer wrote the class rules (#98).** The class table, the position rules and the provenance rule were written and checked by one person against 300 rows for each language. The approximate shares of 9.6 and 0.8 percent are a floor, and an error in the table is an edge of the wrong provenance, or a missing edge.
- **Deduplicated edge counts are not measured (#99).** The spike counted occurrences. How often the 64-edge and 16-candidate caps fire on real repositories is not known.
- **The ordinal search leaves ids to the recompute (#107).** The verifier's search for the ordinal of an id stops at 200,000 hashes in all. An id it did not reach is checked by the recompute only. A forged id passes the model-only check in that case, and fails the recompute.
- **`graph_uses_text` proves bytes on a line and not a use (#108).** A definition line, a comment or a longer name that holds the bytes passes. The recompute decides whether the edge should exist.
- **Languages (#101).** Rust and Python only.
- **A lying blob header (#102).** The testkit has no zlib writer, so the scan is tested with entries that name a tree, a missing object and a corrupt object, and not with an object whose header size disagrees with its content. The code drops a blob longer than `max_blob_bytes` after the read.
- **Timings.** Linux, x86_64 and debug-build timings of the scan are not measured (extends #90).
- **Recursion and self uses.** A use of a symbol inside its own definition is not an edge. A mutual recursion is two edges.

## The verifier
- `graph_symbol` checks a symbol node. From the model alone: at most 20,000 nodes of each kind, a 64-digit id, a name hex of at most 512 digits that decodes to bytes whose escape is `name` (I3), a language and symbol kind that fit the path, a side that fits the state (`removed` is on the old side, every other state on the new), a range that does not wrap, and a path that names a changed file. With the blobs: the range lies inside the file, and the id is the hash of the node's own fields for some ordinal below `text length / name length`. An affected symbol in an unchanged file has no blob in hand and no range or id check.
- `graph_edge_count` reads the `uses` edges out of a node and into a node before any other walk of the edges: at most 64 each.
- `graph_uses_text` checks that the line of each `uses` evidence span holds the bytes of the target's name, found by a linear search that allocates nothing. The target of a removed symbol is its old name.
- `graph_endpoint` takes `defines` from a hunk to a changed symbol and `uses` from a symbol node to a changed symbol. `graph_provenance` takes `defines` as `deterministic` or `approximate` and `uses` as `approximate` or `inferred`. `graph_span` accepts at most `min(evidence_total, 32)` spans on a `uses` edge, each one line on the new side of a changed file. `graph_doc` bounds the hex of any node path.
- The recompute alone checks whether a node or edge should exist, and `graph.incomplete`.

## Consequences
The model gains symbol nodes and `defines` and `uses` edges, so `analyzer_version` changes (the sources and the three new `Options` fields enter it) and every CLI snapshot of a Rust or Python change gains nodes and edges. The new testkit scenarios `symbols` and `uses` are in both registries.

Risks:
- A `uses` edge can read as a call graph. The section above says it is not one.
- Most edges are `inferred`. A reviewer who reads only `approximate` edges sees few of them.
- The uncalibrated numbers (16, 64, 2,000,000, 100,000) are bounds and not measured optima. Issue #99 asks for the real counts.
- The scan reads up to 64 MiB and parses up to the shared 8 MiB for each model, and `check` builds the model twice.

Update (M1.7, #123): the verifier bound on the path of a `doc` or symbol node is 8,192 bytes of path (16,384 hex digits), twice `MAX_PATH_BYTES`. It is not tightened to `MAX_PATH_BYTES`, as the bound of a test node was in M1.5c, because a doc path can be longer than any changed path: it is the path of a directory that is a parent of a changed path, plus `/AGENTS.md` or `/CLAUDE.md`, at most `MAX_PATH_BYTES + 8` bytes. A test in `governs.rs` builds that model and passes `check`. Symbol nodes are at most `MAX_PATH_BYTES` and share the looser bound.

## Undo
Stop emitting symbol nodes, `defines` and `uses`, drop the three verifier codes and the 13 incomplete codes, and remove the three `Options` fields. Each decision names its own undo above (mark every `defines` `approximate`, count `defines` in the per-node bound, skip the unchanged scan and say `uses_scope`).
