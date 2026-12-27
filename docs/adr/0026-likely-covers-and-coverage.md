# ADR 0026: `likely_covers` and `coverage`

Status: Accepted, 2026-12-26 (M1.5c)

## Context
M1.5a built the graph skeleton (ADR 0024). M1.5b added symbols, `defines` and `uses` (ADR 0025). The spec lists `likely_covers` as the last edge kind of M1, and says a reviewer should see which tests may be related to a change, and be told when the engine did not look hard enough to say "none". Spike S5 (`docs/superpowers/spikes/2026-12-26-m1-5-graph.md`, macOS arm64, release builds, public data only; issue #89) measured the recall of each tier, the fan-out and the read cost. No new measurement was made for this part. This ADR holds the decisions and the rulings R82 to R87 (rows in ADR 0018). The plan's "as built" notes record where the build differs from the plan, and the differences are in the sections below.

An edge is a relation of names and of paths, not a test result. No edge changes a hunk id, fingerprint, tier, flag or change kind (ADR 0013, P4), and nothing collapses.

What S5 found, in short. A tier that links by file name finds most tests of both languages. A tier that reads imports adds 2.0 percent for Rust: 2,784 of 3,284 test imports of crate paths name an item that a crate root re-exports, so the module that defines the item is unknown without a re-export map and the crate name needs `Cargo.toml`. The same tier adds 21 percent for Python. Reading every test file of a crate or package costs up to 26.4 MiB in the Python standard library. A full listing of a 249,101-file tree cost 61 to 179 ms, but it holds 250,000 path strings and has no bound for a tree of 5 million files.

## Options
How to find the test files of a changed source file:
1. List the whole head tree once. Rejected: the memory follows the tree, and no bound holds for a very large one.
2. For each changed source path, look in its ancestor directories, and in their children named `tests`, `test`, `benches` and `__tests__`, one read for each distinct tree object. Chosen: the reads follow the changed paths, and the shared tree pass of ADR 0024 already does it for `governs` and the `uses` scan.

Where `coverage` lives:
1. In `graph.incomplete`, one code for each reason. Rejected: `import_unsupported` holds for every Rust file, so `graph.incomplete` would never be empty for a Rust model, and a reader would stop looking at it.
2. On each file entry, with a sorted list of reasons, and only the one resource code `coverage_edges` in `graph.incomplete`. Chosen. R73 stays true: a reader of `coverage.incomplete` never reads "no known test" when it is not empty.

Tier 2 for Rust:
1. Build a re-export map and read `Cargo.toml` for the crate name. Rejected for now: S5 says it adds 2.0 percent. Issue #89 stays open.
2. Rust gets tier 1 only, and says `import_unsupported` on every Rust file. Chosen.

How to read Python imports:
1. Parse each test file. Rejected: it charges the parse budget for files that are not the subject of the change.
2. Scan lines for `import` and `from ... import`. Chosen: the scan reads each byte once, and the cost of a wrong match is one extra link under the cap of 16.

What a test node is:
1. A test function. Rejected: it needs a parse of every test file and links symbols, not files.
2. A test file, or the in-file tests of a source file. Chosen.

## Decision
- **Rust gets tier 1 only. Python gets tier 1 and tier 2.** Tier 1 is the name of the file, and for Rust the tests inside the file. Tier 2 is an import. A Rust file never reads "no known test". Undo: build the Rust import tier (#89).
- **A test node is a test file, not a test function.** An edge runs from the test node to each hunk of the covered source file, not to a symbol. Undo: link symbols later.
- **Tier is not an edge field.** The edge carries provenance only: `approximate` for a name match or an in-file test, `inferred` for an import. Undo: add an edge field before schema v1.
- **Coverage lives on the file.** Each entry of `files` for a Rust or Python source file of content kind `code`, with no reason in `not_analyzed`, has `coverage`. Other entries have no `coverage` key, so their JSON does not change.
- **No full tree listing.** Each directory is read once per tree object, and only if a changed path needs it.
- **The text scan can match inside a string or a docstring.** That edge is `inferred`, and the cap of 16 limits the harm. A `;` in a string can start a spurious statement too (see R85). Undo: parse the test files and charge the parse budget.
- **In-file Rust tests are found by tree, not by text,** on the head side. An attribute in a comment or a string is no test.
- **A hunk that is itself in a test file gets no edge.** Its file has no `coverage`.
- **No new hunk flag**, for the reason of ADR 0024.

### R82, nodes and edges
`Node` gains the kind `test`, rank 3 after `doc` 0, `changed_symbol` 1 and `affected_symbol` 2. The JSON is `{kind, id, path, path_bytes_hex, state}` and `state` is `unchanged`, `modified` or `added`. A deleted test file is not at the head and is never a node. `EdgeKind::LikelyCovers` has rank 6 and the JSON name `likely_covers`. It runs from a test node to a hunk of the source file, with provenance `approximate` or `inferred` (never `deterministic`), one evidence span (the hunk's own span, as for `defines`) and `evidence_total` 1.

The id of a test node is the lowercase hex SHA-256 over the domain `tst1`, then one byte (0 for a test file, 1 for the in-file tests of a source file), then the path bytes, each part framed by its length as a `u64` little-endian (ADR 0013). The kind is in the hash, so the two kinds at one path are two nodes. A test node exists only if an edge uses it.

Caps: 20,000 test nodes (`coverage_edges` when cut, and the edges of an unadmitted node are dropped), at most 16 test nodes for one source file, at most `min(16 * hunks, 100,000)` `likely_covers` edges in all, and at most 16 incoming edges on a hunk.

### R83, the `coverage` field
Each file entry that gets `coverage` has `{checked, incomplete, links}`. `checked` is the sorted list of tiers that ran over the file: Rust `["in_file","name"]`, Python `["import","name"]`. `incomplete` is the sorted list of reasons a tier stopped or could not run for this file, with no repeats:
- `bad_object`: a directory or a test entry was not a readable object of its kind.
- `dir_entries`: a directory was cut at `MAX_DIR_ENTRIES`, was not read because the entry budget or the lookup budget was spent, or held a test path over the path limit (`MAX_PATH_BYTES`, in tier 1 and in tier 2).
- `import_unsupported`: Rust, always. Imports of Rust files are not read.
- `imports_truncated`: a Python test file was cut at the line or name bound of the scan, or the match work was spent.
- `read_bytes` and `read_files`: the read counters stopped tier 2 (`read_bytes` for the byte counter, or for a test blob over `max_blob_bytes`, which is skipped; `read_files` for the file counter).
- `test_ranges_truncated`: Rust, the head side had more than 1,024 test items, so later test code may get in-file edges.
- `tests_truncated`: more than 16 tests were found, or a node or edge cap cut a link.

`links` is the number of test nodes linked to a hunk of the file, at most 16. A file in `not_analyzed` has no `coverage`. The UI text "no known test (checked: ...)" is allowed only when `links` is 0 and `incomplete` is empty.

### R84, tier 1 (as built, Task 38)
For a source file with stem `s` (the file name without its extension; `mod.rs`, `lib.rs`, `main.rs` and Python `__init__.py` have no stem match):
- Rust candidates in the same directory: `<s>_test.rs`, `<s>_tests.rs`, `test_<s>.rs`, `<s>/tests.rs`, and `tests.rs` for a `mod.rs` module directory. In each ancestor directory `D` (the file's own directory included): `D/tests/<s>.rs`, `D/tests/test_<s>.rs`, `D/benches/<s>.rs`.
- Python candidates: `test_<s>.py` and `<s>_test.py` in the same directory, and the same two names in `D/tests/`, `D/test/` and `D/__tests__/` of each ancestor. For an `__init__.py`, `test_<dir>.py` and `<dir>_test.py` likewise.
- A candidate counts only if the head entry is a regular blob (never a symlink, a submodule or a tree) with exactly those bytes, and its object is a blob. A candidate whose whole path is longer than `MAX_PATH_BYTES` is no test node, as in tier 2: it is left out, and the file says `dir_entries`. A file is never its own test. Names compare by exact bytes, by binary search in a sorted list of the names of the directory, never by prefix.
- In-file (Rust): the head side has an `attribute_item` whose trimmed text is `#[cfg(test)]` or `#[test]`. The test ranges are the byte ranges of the item that follows each such attribute, at most 1,024. A hunk with lines is inside a test range when the range that starts at or before its first byte of code (ASCII white space at both ends does not count) ends at or after its last. A hunk that straddles an edge has code outside and is linked. A pure deletion is inside only when the start of the line that follows it is strictly inside a range. Every hunk that is not inside gets `likely_covers` from the in-file node, `approximate`.
- The stage applies each candidate of the shape `D/tests/<s>.rs` to every ancestor that has the test directory, from the last two components of the path. A path 1,024 deep costs no list as long as the path. A test pins that the set is the same as the list for the whole path.
- The state of a name-matched test node follows its changed file: `added` for status `added`, `modified` when the two blob ids differ, else `unchanged` (an exact rename is `unchanged`). The in-file node takes the state of the source file.
- A directory that failed, was cut or was not read puts `bad_object` or `dir_entries` into the `coverage.incomplete` of every file whose lookups include it: its ancestors, their test directories and its stem directory. A missing directory is empty and says nothing. A lying entry (a file mode that names no blob) is `bad_object` for the file that looked it up.
- Budgets. `MAX_COVER_ENTRIES_TOTAL` entries listed in a model, shallowest directories first, and `MAX_COVER_PROBES` lookups in a model, counted for a file before any is made. A file that does not fit what is left, and every later one, is not looked up and says `dir_entries`.

### R85, tier 2 (Python, as built, Task 39)
Tier 2 runs once for all the Python sources of a model, so a test file is read once whichever sources it imports.
- The test files are the Python blobs named `test_*.py` or `*_test.py` in the directory of each Python source and in the `tests`, `test` and `__tests__` children of each of its ancestors. They are taken in path order, and only the first `left + 1` are kept, where `left` is what the `uses` scan (R79) left of `max_graph_read_files`. The extra one tells that a further file exists. A path longer than `MAX_PATH_BYTES` cannot be a node: it is not read, and the files say `dir_entries` (a reuse of that code, see Known limits). The collection stops at `MAX_COLLECT_WORK` names and directories and says `dir_entries`.
- The read counters are the ones of the `uses` scan. R79 runs first, and tier 2 reads from what is left. A file is counted for each path before it is read. The size comes from the object header. A blob over `max_blob_bytes` is skipped and says `read_bytes`. A blob that would pass the byte cap ends the stage and says `read_bytes`. A blob that sits at many paths is read, scanned and matched once, and its bytes are counted once. An object that cannot be read says `bad_object`.
- Import extraction is a scan of bytes, with no parse. A statement starts at the first non-blank byte of a line and after each `;`. A statement whose first word is `import` gives each dotted name of the comma list (an `as` alias is dropped). A statement whose first word is `from` and whose next word is a dotted name that does not start with `.` gives that name and each `name.item` of the `import` list. The list may be in parentheses: it is then read over line ends, blank lines and `#` comments, with a trailing comma and aliases, up to its `)`. A `(` that does not close before the end of the file or a bound is a cut: the names read are kept and the file says `imports_truncated`. A backslash before a line end continues the statement, in a list with or without parentheses, under the same bounds (as built, F1: the continuation is followed, and is not reported as a cut). A `#` ends the rest of its line, so a `;` in a comment starts nothing. Relative imports are skipped. At most 4,096 lines for a file (a statement counts one, and each line end it crosses counts one more), 256 names for a statement, 4,096 bytes for a name and 1 MiB of names in all. A cut says `imports_truncated`.
- A source file `p/q/m.py` has the components `[p, q, m]`, and `__init__` is dropped. A name reaches a source when its components equal a suffix of the source's components, so `p.q.m` reaches `src/p/q/m.py` and `p.q` reaches `src/p/q/__init__.py`. An item name matches nothing. There is no tree lookup to tell a module from an item.
- Matching is indexed by the last component of each source, so a name is tried against the sources that end like it. A source that has 17 test files is full, and it is dropped from the index. A try reads the path of the source from its end, one directory component for each part of the name at most, and does not count the components of the path, so a deep path costs no more than its file name. A long component is read whole. The work is counted, not timed: `MAX_MATCH_WORK` counts names, sources tried, name parts, and one unit for each 16 bytes of path read. When it is spent the stage stops and says `imports_truncated`.
- A stop is said on every Python source, not only on the ones it could have affected. A test file that was not read could have imported any of them. The reasons are `read_files`, `read_bytes`, `imports_truncated`, `bad_object` and `dir_entries`. Nothing is skipped without one of them.
- A test reached by import only is `inferred`. A test reached by name too keeps the name match, `approximate`. The tests of a source are kept in the order name matches by path bytes, then import matches by path bytes, then the in-file node. More than 16 sets `tests_truncated`.

### R86, the verifier
Two new codes, a new rule for one edge kind, and four widened checks. All of them read the model alone. See ADR 0017, Update of M1.5c.
- `graph_test_node`: at most 20,000 test nodes, counted before any node is read; the node has an edge and no symbol fields; its `state` is `unchanged`, `modified` or `added`; the hex of its path is at most twice `MAX_PATH_BYTES` before it is decoded; its `path` is the escape of the bytes (I3); its id is the hash of its own fields for one of the two kinds (the check hashes the path under each); the path of an in-file node is the new path of a changed file; the path of a file node is not the path of a file the model lists as deleted.
- `graph_coverage`: for each file, `coverage` exists only for a file with a new path whose language by path is Rust or Python, whose content kind is `code` and that has no reason in `not_analyzed`. `checked` and `incomplete` are at most as long as their closed sets (read before either is walked), in the set, sorted and without repeats. `checked` is the two tiers of the language. `incomplete` has `import_unsupported` for Rust and not for Python. `links` is at most 16 and equals the number of distinct test nodes that have a `likely_covers` edge into a hunk of the file. A file with no `coverage` has no such edge into its hunks.
- `graph_span`: a `likely_covers` edge has exactly one span and `evidence_total` 1.
- `graph_endpoint` takes `likely_covers` from a `test` node to a hunk, and a test node is an endpoint of no other kind. `graph_provenance` takes `approximate` or `inferred`. `graph_edge_count` takes at most 16 incoming `likely_covers` edges for a hunk, counted before any other walk of the edges. The edge cap gains `min(16 * hunks, 100,000)`, worked out from the hunks.
- `graph_coverage` runs last among the model-only checks, after the checks of the files and of the classification. A model that fails one of those says that code first, as before.
- Whether a test node or an edge should exist, and the reasons of `coverage.incomplete`, are the recompute's to say. The verifier does not read the head tree beyond the changed files.

### R87, incomplete
One new `graph.incomplete` code, `coverage_edges`, for the node cap and the edge cap. The known set has 18 codes. Per-file reasons never enter `graph.incomplete`.

## Bounds
| Bound | Value | Reason |
|---|---|---|
| `MAX_TEST_NODES` | 20,000 test nodes per model | Matches the cap of each symbol kind. Past it no more nodes are made, the edges of an unadmitted node are dropped, `graph.incomplete` says `coverage_edges` and the files that lost a link say `tests_truncated`. |
| `MAX_COVERS_PER_HUNK`, `MAX_TESTS_PER_FILE` | 16 | S5: a source file has up to 16 tests that a reviewer reads. Each test node links every hunk of the file, so a hunk has at most 16 incoming edges. Past it, `tests_truncated`. |
| `MAX_COVERS_EDGES` | 100,000 `likely_covers` edges, and `min(16 * hunks, 100,000)` by the hunks of the model | Bounds the edge list and the verifier. Past it, `coverage_edges` and `tests_truncated`. |
| `MAX_COVER_ENTRIES_TOTAL` | 1,048,576 directory entries listed in a model, shallowest first | 16 directories of the cap of one. Bounds the retained names. A round bound, not a measured limit. Past it, `dir_entries`. |
| `MAX_COVER_PROBES` | 4,194,304 name lookups in a model | A lookup is a binary search. A model of 250,000 files that each find a few directories stays under it. Past it, `dir_entries`. |
| `MAX_DIR_ENTRIES` (reused) | 65,536 entries in a directory | The shared tree pass of ADR 0024. Past it, `dir_entries`. |
| `MAX_TREE_BYTES` (reused) | 16 MiB for a tree object | A larger tree is not loaded. `dir_entries`. |
| `MAX_TEST_RANGES` | 1,024 test ranges for a Rust side | Bounds the sorted ranges of one file. Past it, `test_ranges_truncated`. |
| `MAX_COLLECT_WORK` | 4,194,304 names and directories looked at while Python test files are collected | A deterministic count, not a clock (I5). Past it, `dir_entries`. |
| `MAX_IMPORT_LINES` | 4,096 lines for a file: each statement, and each line end it crosses (a list in parentheses, a backslash) | A 1 MiB file of imports does not cost 1 MiB of names, and a list that never closes is read for at most 4,096 lines. Past it, `imports_truncated`. |
| `MAX_NAMES_PER_LINE` | 256 names for a statement, over all its lines | A comma list is not a fan-out. Past it, `imports_truncated`. |
| `MAX_IMPORT_NAME_BYTES` | 4,096 bytes for a dotted name | A name longer than a path (`MAX_PATH_BYTES`) can never match. Past it the name is dropped and `imports_truncated`. |
| `MAX_IMPORT_BYTES` | 1 MiB of names in a file | Each name is charged its length and 24 bytes for its `Vec`. 4,096 lines that repeat a 4,096-byte module before 256 names would give 4 GiB. Past it, `imports_truncated`. |
| `MAX_MATCH_WORK` | 16,777,216 units in a model (a name, a source tried, the parts of a name, and one for each 16 bytes of path read) | A deterministic count, not a clock (I5). The 16 bytes are from a debug-build measure: 93 us for a try that reads a 4,000-byte file name, 0.5 us for a short or a deep path. A round bound, not a measured limit. Past it, `imports_truncated`. |
| `KEEP` | 17 test files for a source in tier 2 | One more than the 16 a source may link, so a 17th is known. |
| `Options::max_graph_read_files` (reused) | 1,024 files, shared with the `uses` scan | S5 REC: tier 2 reads under the counters of the `uses` scan. R79 runs first. `read_files`. |
| `Options::max_graph_read_bytes` (reused) | 64 MiB, shared with the `uses` scan | The same. `read_bytes`. |
| `max_blob_bytes` (reused) | 1 MiB for a test blob | A larger blob is never read. `read_bytes`. |
| `MAX_PATH_BYTES` (reused) | 4,096 bytes for a test path | A changed path may not be longer (R38), and the verifier bounds the hex of a node path before it decodes it. A longer test path is not a node, in tier 1 (not made) and in tier 2 (not read), and the file says `dir_entries`. |
| Verifier: test nodes | 20,000, and `2 * 20,000 + 20,000 + 8 * hunks` nodes before any is counted | `graph_test_node`, `graph_doc`. |
| Verifier: edges | the M1.5b cap plus `min(16 * hunks, 100,000)` | `graph_span`, read before any edge. |
| Verifier: incoming edges | 16 `likely_covers` edges for a hunk | `graph_edge_count`, read before any other walk of the edges. |
| Verifier: path hex | 8,192 hex digits for a test node (a path of `MAX_PATH_BYTES`), before any decode | A hostile model must not allocate by its own length. The stage makes no test node over `MAX_PATH_BYTES` (F3), so the bound is that of the stage. |
| Verifier: coverage lists | `checked` at most 3 entries, `incomplete` at most 8, `links` at most 16 | Read before either list is walked. `graph_coverage`. |

## What an edge does not mean
- A `likely_covers` edge says a test file has a name, or an import, that points at the source file. For an in-file edge it says the source file holds a `#[cfg(test)]` or `#[test]` item outside the lines of the hunk. It never says the test runs, passes, or covers a line. No label or message of the tool says "covers": only the name of the kind, `likely_covers`, has the word.
- `approximate` says a name or a position matched. `inferred` says an import line holds the dotted name of the source. Neither is a proof. An import line may sit in a string or a docstring.
- A test node is a file. Sixty tests in one file are one node, and an edge to a hunk does not say which of them is about it.
- A missing edge is not proof that no test exists. A file with `links` 0 and an empty `incomplete` has been checked by the tiers named in `checked`, and by no others. A Rust file always has `import_unsupported`, so it never reads "no known test".
- `coverage.incomplete` says what the engine could not do for this file. It is not a verdict on the file.
- A hunk inside a Rust test module gets no in-file edge, since the test module is the test. It can still get a name-matched edge, since the hunk edits a source file that a test file names.
- No edge ranks, hides or collapses anything.

## Known limits
Each limit that has an issue names it. Each has an issue.
- **Rust imports and re-exports (#89).** A Rust test that reaches the source by `use my_crate::Thing` is not linked. The module of `Thing` is unknown without a re-export map and `Cargo.toml`. A Rust file says `import_unsupported`.
- **The text scan of Python imports (#112).** A name inside a string or a docstring gives an `inferred` link. The cost is one extra link under the cap of 16.
- **Relative imports (#113).** `from . import x` and `from .a import b` are skipped.
- **`conftest.py` (#114).** A fixture file is not read. A test that reaches the source only through a fixture is not linked.
- **`importlib` and dynamic imports (#115).** A module named by a string is invisible.
- **`#[path]` (#116).** A Rust `mod` attribute that points at a file by path is not followed. A test module in a file with another name is not matched by name.
- **A Python source root is unknown (#117).** The suffix rule has no `src` or package root, so `p.q.m` can link a test to a different package of the same dotted tail. The edge is `inferred`.
- **Other languages (#101).** Rust and Python only. A Go or TypeScript file has no `coverage`.
- **One test node for a file, not for a test (#118).** A node does not say which test function is about a hunk.
- **`cfg(test)` is read by tree for the head side only (#119).** The base side has no test ranges. A hunk that is a pure deletion is placed by the line that follows it.
- **A test path over the path limit reports `dir_entries` (#120).** This holds in both tiers. It reuses the code of a directory that was cut. A reader cannot tell the two apart. A separate reason would be clearer.
- **A stop sets the reason on every Python source (#120).** Tier 2 does not know which source a file it did not read would have imported, so every Python source says `read_files` or `read_bytes`. The flag is coarse.
- **Nested test directories are not read (#121).** Only the children `tests`, `test`, `benches` and `__tests__` of each ancestor `D` are read by tier 1. Tier 2 for Python reads the directory of each source and `D/tests/`, `D/test/` and `D/__tests__/`; `D/benches/` is for Rust candidates only. A file in a subdirectory of them, such as `tests/unit/test_m.py`, is never found by tier 1 or tier 2.
- **A compound statement on one line is missed (#112).** The scan reads a statement only when `import` or `from` is its first word, so a clause before it hides it: `if True: import pkg.m` and `try: import a` give no names. With the `;` split, `if x: import a; import b` gives only `b`. The result is a missed link, silently.
- **A dotted name is read only when it is written without breaks (#112).** Python reads `import a.\` with `b` on the next line, and `import a. b`, as `a.b`. The scan gives no names for either. For `import a . b` and `import a .b` it gives `a`, not `a.b`, so a link to the module `a.b` is missed. Every case is a missed link.
- **The `;` split is a text scan (#112).** A `;` inside a string can start a spurious statement, so `s = 'a; import b'` gives the name `b`. A `#` inside a string hides the rest of its line, so `s = '#'; import a` gives nothing. The first case gives an `inferred` link under the cap of 16, the second a missed link.
- **Backslash handling (#112).** A backslash before a line end continues an `import` or `from` statement, under the line and name bounds, and is not reported as a cut. A backslash continuation in the middle of a statement that is not an import is not followed, so an import that starts on the continued line is read as a statement of its own. A backslash that is followed by anything but a line end is not a continuation.
- **The JSON key `coverage` is a name, not line coverage (#122).** It says which tiers ran and what they could not do. It may be renamed before schema 1.
- **The path bound of doc nodes is looser than ADR 0025 says (#123).** M1.5c tightened it for test nodes only.
- **Timings (extends #90).** Linux, x86_64 and debug-build timings of the stage are not measured.

## The verifier
See R86 above. The checks that read the model alone are `graph_test_node` (in `check_test_node`, called for each `test` node from `check_docs`) and `graph_coverage` (`check_coverage`). The recompute alone checks whether a node, an edge, a `coverage` or an incomplete code should exist: a removed link, an added link and a changed `coverage` each fail it.

## Consequences
The model gains test nodes, `likely_covers` edges and `coverage` on the file entries of Rust and Python source files, so `analyzer_version` changes and every CLI snapshot of a Rust or Python change gains `coverage`. The new testkit scenarios `coverage` and `coverage_py` are in both registries. One existing test helper was changed in the commit that added the checks: `claim` in `verify.rs`, which forges a `not_analyzed` entry, now clears the `coverage` of the file, as the engine would.

Risks:
- A `likely_covers` edge can read as a test result. The section above says it is not one, and the word is not used.
- Most Python links by import are `inferred`, and a source root is unknown.
- The bounds of 16, 1,048,576, 4,194,304 and 16,777,216 are round bounds and not measured optima. Their effect on real repositories is not measured.
- Tier 2 reads up to the shared 64 MiB for each model, and `check` builds the model twice.

Update (M1.7): `coverage` is now `test_links` (R94). The key of a file entry, the Rust type, the verifier code (`graph_coverage` is `graph_test_links`) and the `graph.incomplete` code (`coverage_edges` is `test_link_edges`) have the new names, because `coverage` reads as line coverage. This ADR keeps the old names as history.

## Undo
Stop emitting test nodes, `likely_covers` and `coverage`, drop the two verifier codes and the one incomplete code. Each decision names its own undo above (build the Rust import tier, link symbols, add a tier field to the edge, parse the test files).
