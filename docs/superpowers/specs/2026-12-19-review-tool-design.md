# review-tool design

Status: approved plan, 2026-12-19. Decisions are in `docs/adr/`. This document gathers the design and fixes the details a builder needs.

## Intent

One human reviews code and prose changes made at high volume by coding agents. A raw diff strips the relationships that review needs: why a hunk exists, what depends on it, which rule governs it, what tests it. review-tool rebuilds those relationships deterministically, removes clerical work (navigation, noise recognition, context fetching, bookkeeping), and leaves every judgment to the reviewer. It treats governance and design files as high-leverage changes.

It must beat a colorized diff for agent changes, which are heavy in Markdown, agent config and code.

## Goals

- Show a change's composition at a glance, walk it cohort by cohort, show what each hunk relates to, review governance changes clause by clause, record what was reviewed, show only what changed after a new revision, and open the raw diff at any moment to confirm nothing was hidden.
- Keep the core usable without a UI, so a CLI and a later server can share it.

## Non-goals and anti-goals

- No language model in v0, no verdicts, no write-back to GitHub, no CI artifact ingestion, no mutation testing, no multi-user features, no plugins, no dashboards (see `BACKLOG.md`).
- Anti-goal: a result that looks right while hiding a hunk. A tool that is fast and wrong about conservation has failed.
- Anti-goal: leaking anything from the owner's private repos into this public one.

## Constraints

The principles and invariants in `CONSTITUTION.md` (P1 to P7, I1 to I7) bind every part. Platforms are macOS and Linux (ADR 0002). Rust, edition 2024, toolchain pinned in `rust-toolchain.toml`.

## Approaches considered

One approach survived, so there was no menu. The alternatives that did not survive:
- Shelling out to `git`: runs repo-configured programs (ADR 0008).
- `git2` instead of `gix`: cannot filter repo-local config, though it ignores textconv and filters.
- A graph database: the brief says no. The graph is in memory.
- One class list: hides structure (ADR 0011).
- File-level reviewed marks: too coarse for carry-over (ADR 0013).

## Architecture

```
review-core    git read (gix, isolated), units, hunks, model, classify, graph, cohorts, conservation; later governance, interdiff
review-cli     `review-tool` and `rvt`: model, raw, check; later schema
review-testkit dev-only (`publish = false`): synthetic repos for tests, the poisoned fixture, the `fixture` bin
review-store   M2: SQLite behind a Store trait
review-ui      M2: shell chosen by the spike
review-mirror  M4: tool-owned bare mirror
review-github  M5: read-only API
```

`review-core` has no network, no UI and no HTML. Only `review-mirror` and `review-github` may fetch. Each crate is created in the milestone that needs it.

After M0b, three crates exist. `review-core` holds `repo` (the hardened open and blob reads), `changes` (file-level changes, rename tracking), `linediff` (line hunks, `apply_hunks`, `validate_hunks`), `id` (fingerprints and ids), `model` (`build_model`, `analyzer_version`), `verify` (`check_conservation`), `text` (`escape_text`), `options` and `error`. `review-cli` is a thin shell over it. `review-testkit` replaces the `tests/fixtures/` directory of the first plan, so that core and CLI tests share one builder. Engine rules for editors are in `crates/review-core/AGENTS.md`.

## The model

The model is a pure function of (base, head, merge-base, rule sources, analyzer version) (ADR 0012). The JSON has `schema_version`, the recorded oids, `units`, `hunks`, `cohorts`, `nodes`, `edges`, `graph` and `not_analyzed`. From M1.6 the model emits `cohorts`, after `hunks` and before `nodes` (ADR 0027); `units` is not emitted yet. Order is by content-derived ID.

**Units and hunks.** See ADR 0009. Hunk ID and fingerprint: ADR 0013. Hunks carry zero context lines.

**The JSON as M0b emits it.** `review-tool model` prints the model with `schema_version` 1 from M1.7, frozen by ADR 0012 (M0b to M1.6 printed 0, unstable): after 1 the schema only grows by adding optional fields (ADR 0028, R93). M3.1 sets it to 2 (clause nodes, `in_clause` edges, a reason: ADR 0030, R98), M3.2 adds `clause_matches` edges and their `matched` field (ADR 0031, R104) and M3.3 adds `wording` on clause nodes (ADR 0032, R107), unstable until the M3.5 freeze; M3 bumps it once. `review-tool schema` prints its JSON Schema. Fields appear in this order, with no map, so the text is deterministic.
- `schema_version`, `analyzer_version` (ADR 0012).
- `revisions`: `base`, `head`, `merge_base`, as full lowercase oids. The diff is `merge_base..head`.
- `rules`: `explicit` (true if `--rules` was given) and `oids` (the rules commit, exactly one in M0b).
- `config`: `source` (`rules` if the rules commit has the file, whether `--rules` was explicit or defaulted to `--base`, else `builtin`), `path` (`.review-tool/config.toml`), `oid` (the blob id or null), and `reason`, which is present only as `too_large` when the rules commit's config is over the blob cap. The file is not parsed in M0b. From M1.1 `config` also has `error`, present only when the rules commit's config is rejected (ADR 0020, R42): one of `parse_error`, `unknown_version`, `unknown_key`, `invalid_glob`, `negated_glob`, `too_many_globs` or `glob_work_exceeded` (R44). Then every hunk has the flag `config_error`. For a config code `source` is `builtin` and `oid` is still the blob id. For `glob_work_exceeded` the source is unchanged (`rules` if the config applied), because the config's globs classified the files before the budget ran out; every later file is `t0`. A valid config gives `source` `rules` and no `error`. `too_large` keeps its shape (`source` `builtin`, `oid` null, `reason`). `rules.oids` lists the rules commit, the merge base and, with an explicit `--rules`, `base`, without repeats (R41).
- `files`: one per changed file, sorted by path bytes. `status` (`added`, `deleted`, `modified`, `renamed`, `copied`, `type_change`), `old_path` and `new_path` (escaped text), `old_path_bytes_hex` and `new_path_bytes_hex` (the exact bytes, lowercase hex), `old_mode` and `new_mode` (octal strings), `old_oid` and `new_oid`, `similarity_percent` (100 for an exact rename, null for other statuses).
- `hunks`: sorted by (file, `old_start`). `id`, `fingerprint`, `file` (an index into `files`), `old_start`, `old_len`, `new_start`, `new_len`, `change_kind` (`edit`, `renamed`, `moved`, `whitespace_only` or `mechanical`; M1.2: `renamed` is a label for a pure rename, ADR 0011; M1.4: the other three are labels for an eligible hunk only, meaning tier not `t0`, no flags and no mode change, R61, ADR 0023), optional `confidence_milli` (0 to 1000, on `mechanical` hunks only), `content_kind` (`governance`, `test`, `config`, `generated`, `lockfile`, `prose` or `code`, by path: ADR 0021), `tier` (`t0` to `t3`: the file's tier, the higher of its old and new path) and `flags` (sorted by name, no repeats; M1.1 emits `config_error` and `rules_changed`; M1.2 adds `bidi`, `zero_width`, `control`, `claims_generated` and `lockfile_new_source`, computed from the added lines and from the head `.gitattributes` and `Cargo.lock`, ADR 0021; `lockfile_new_source` reads `Cargo.lock` only, other lockfile names are labeled `lockfile` and `t3` but their sources are not inspected, issue #66; `confusable` is not emitted, issue #67). Offsets are 0-based line offsets and counts. Every file has at least one hunk. A file with no line changes, or one that is not analyzed, has one hunk with all four numbers 0.
- `nodes`, `edges`, `graph` (M1.5a, ADR 0024), after `hunks` and before `not_analyzed`, always present. `nodes` holds the doc nodes only: `kind` (`doc`), `id` (SHA-256 under the domain `gov1`), `path`, `path_bytes_hex` and `state` (`unchanged`, `modified` or `deleted`). Hunks are nodes by their `id` and are not repeated. `edges` have `kind`, `from`, `to`, `provenance`, `evidence`, `evidence_total` and, for `governs` only, `scope`. `evidence` is a list of spans `{ file, side, start, len }` with a 0-based line offset and count, `side` `old` or `new`, and `file` an index into `files`. `graph.incomplete` lists the bounds that cut the graph: `bad_object`, `dir_entries`, `docs_per_hunk`, `move_items`. Nodes sort by (kind, id), edges by (kind rank, `from`, `to`).
- `not_analyzed`: `file` (an index into `files`: the join key), `path` (escaped), `path_bytes_hex` (the exact bytes of that path, lowercase hex) and `reason`, in that order, sorted by path bytes and reason. The path is the one that names the file: its `new_path`, else its `old_path`, and the hex is that side's `*_path_bytes_hex`. Reasons in M0b: `binary`, `submodule`, `symlink`, `too_large`, `lfs_pointer`, `non_utf8`, `rename_limit_exceeded`, `hunk_cap_exceeded`, `diff_budget_exceeded`, `bad_object`. The others in the list below arrive in M1.

The JSON has no `units` yet. Hunks and files are in order of path and line, not of content-derived ID. Nodes and edges are sorted by their ids (ADR 0024). Cohorts are in the order of ADR 0027, and their members are sorted by hunk id.

**Classes.** Two axes, flags that only add attention, and a strict collapse rule: ADR 0011. Tiers: ADR 0005, rules source: ADR 0010. The config file is `.review-tool/config.toml`. In M0b only its oid is recorded. From M1.1 it is parsed. ADR 0020 sets the schema (`version = 1`, `[tiers]` with `t0` to `t3`, `generated`, `[[governs]]`), the tier rule (the highest tier any glob gives, `t2` for an unmatched path, the built-in match is a floor that a config can raise but not lower), the rules union (rules commit, merge-base and, with an explicit `--rules`, the `--base` commit; the last two add `t0` globs only), the config errors (built-ins apply and every hunk gets the flag `config_error`) and the glob bounds. A change under `.review-tool/` is `t0` with the flag `rules_changed`. From M1.2 the content kind is computed by path (precedence: `generated` glob, lockfile name, governance, test, config, prose, code), `renamed` is emitted, and the flags that come from text are emitted: ADR 0021. `lockfile_new_source` is set for a `Cargo.lock` that gains a `source`, or whose sources cannot be compared (a side does not parse, or the pair was not diffed: over a cap or a bound), with an empty baseline for a file that takes the name by a rename from another name (R50). Other lockfile formats are labeled `lockfile` but not inspected (issue #66).

**Graph.** The graph is in memory only, in sorted vectors. M1.6 has no petgraph: its `tarjan_scc` is recursive and overflows the stack at 5,000 nodes in a debug build, so union-find, an iterative Tarjan and Kahn's algorithm are our own code (ADR 0027). The JSON emits its own nodes and edges.
- Node kinds: hunk, changed symbol, affected unchanged symbol, test, governance clause (M3), revision (M4). Hunks are nodes by their `id` and are not repeated in `nodes`. M1.5a emits the `doc` node, the file of a governing doc. M1.5b emits `changed_symbol` and `affected_symbol` nodes for Rust and Python (ADR 0025): a changed symbol is a definition that a hunk overlaps, or a removed one, and an affected symbol is an unchanged definition that holds a use of one. A symbol is a node only if an edge uses it. M1.5c emits `test` nodes (ADR 0026): a test file, or the in-file tests of a Rust source file. A test node is a node only if an edge uses it.
- Edge kinds in M3: `in_clause` (a hunk to a clause it meets, M3.1) and `clause_matches` (a head clause to the base clause it was paired with, with the pass, the score, whether the normalized text is equal and where the clause went: in place, moved or reordered; M3.2, ADR 0031). A pair says nothing about meaning.
- Wording in M3.3: a clause node of a heading, paragraph or table row has an optional `wording` (its modal words by byte range and lexicon entry, and for a clause that changed its classes, the rules that fired, a confidence and, for `rescoped`, the bytes that are evidence). It says where a modal word moved on the lexicon scale and nothing about the effect (ADR 0032).
- Edge kinds in M1: moved-from, same-edit-as, defines, uses, likely-covers, governs. M1.5a emits `moved_from`, `same_edit_as`, `deviates_from` and `governs` (ADR 0024). M1.5b emits `defines` (from a hunk to a changed symbol it overlaps) and `uses` (from the innermost definition around a use site to the changed symbol it names, with sites in changed files and in the unchanged files of their directories). M1.5c emits `likely_covers` (from a test node to a hunk of the source file; `approximate` for a name match or an in-file test, `inferred` for a Python import; never `deterministic`; ADR 0026). A `moved_from` edge joins the hunk that holds a removed item to the hunk that holds the same item added, from items of 2 lines or more with equal trimmed bytes that occur once on each side. `same_edit_as` and `deviates_from` point from a hunk to the representative of its mechanical group. `governs` runs from a doc node to each hunk under it. M3 adds clause-level governs and supersedes between ADRs. M4 adds supersedes between revisions.
- Every edge has `provenance` (deterministic, approximate or inferred) and evidence spans (file index, side, 0-based line offset and count, at most 32 items with the exact count in `evidence_total`). An edge cannot be built without a provenance its kind allows. `defines` is `deterministic` where a hunk overlaps the symbol's own lines in a file that parsed clean, and `approximate` where the hunk is on the header or on a comment, attribute or decorator before the symbol. `uses` is `approximate` or `inferred`, never `deterministic`: no tags run, the walk matches names by exact bytes and cannot resolve them, so `approximate` needs one changed symbol and one definition of the name with a fitting kind, and every method call, macro token tree or shadowed name is `inferred` (ADR 0025).
- Likely-covers uses tiers in order: path and name convention, then import reachability. Rust has the name tier and in-file tests, and Python the name tier and an import tier (a text scan of import lines under the read counters of the `uses` scan). It is never called "covers": an edge says a test file has a name or an import that points at the source file, and never that the test runs, passes or covers a line. A file entry of a Rust or Python source file has `test_links: {checked, incomplete, links}` (R83, named `coverage` until M1.7): `checked` is the tiers that ran, `incomplete` the reasons a tier stopped or could not run for the file (`import_unsupported` for every Rust file), and `links` the test nodes linked, at most 16. The UI text "no known test (checked: ...)" is allowed only when `links` is 0 and `incomplete` is empty. A file with a reason in `not_analyzed` has no `test_links`. The one `graph.incomplete` code of this part is `test_link_edges` (ADR 0026, R94).
- Governs: `AGENTS.md` and `CLAUDE.md` of the rules commit's tree govern their directory subtree, every ancestor doc nearest first and at most 8 for a hunk, plus explicit `[[governs]]` globs in the config in force. An edge says a doc is in force by path, not that the change obeys it. A missing edge is not proof of absence while `graph.incomplete` is not empty.

**Cohorts.** The components of the hunks under `moved_from`, `same_edit_as`, `deviates_from` and a shared changed symbol (`defines`). Each hunk is in exactly one cohort, and a hunk with no relation is a cohort of 1. `uses`, `likely_covers` and `governs` never join: they join most of a range into one cohort in the spike. A `uses` edge that is not `inferred` orders the cohorts, the defining cohort first. A cycle of cohorts condenses into one cohort (SCC). The order is topological with a tie-break by the smallest member hunk id. A cohort id is a hash of its member ids (`coh1`). A cohort says the hunks relate by an edge or one symbol, not that they belong in one sitting or are safe together (ADR 0027).

**Not analyzed.** `not_analyzed[]` entries have a file index, a path (escaped text and exact bytes) and a reason: unsupported_language, parse_error, too_large, binary, submodule, symlink, non_utf8, lfs_pointer, parse_budget_exceeded, rename_limit_exceeded, hunk_cap_exceeded, diff_budget_exceeded, bad_object, diff_work_exceeded. Tree-sitter parses are bounded by the recovery rule and counters (ADR 0022, R54), not by the progress callback alone. A file that does not parse, or has no grammar, keeps its line hunks. Blob size is read from the object header before the blob.

## CLI

`review-tool model --repo PATH --base REV --head REV [--rules REV]` prints the model as JSON. `raw` prints the raw diff with control characters escaped. `check` recomputes and verifies conservation. `schema` prints the JSON Schema of the model JSON (ADR 0028). Exit codes: 0 pass, 1 conservation failure, 2 usage error. `--base` is the diff base. `--rules` names where rules are read from and defaults to `--base`. For a stack, pass the trunk root. The tool computes the merge-base and prints the base, head, merge-base and rule-source oids on every run (ADR 0010).

As implemented in M0b:
- `review-tool model|raw|check --repo PATH --base REV --head REV`, with `--repo` defaulting to `.`. `review-tool schema` takes no argument, reads no repository and no stdin, and prints the schema (M1.7). `model` and `check` also take `--rules REV`. `raw` has no `--rules`. A revision that is empty or starts with `-` is refused. The caps (1 MiB per blob, 5,000 hunks, 64 MiB of line-diff input per model (`max_total_diff_bytes`), 4,000,000 lines of line-diff input per model (`max_total_diff_lines`), 250,000 changed entries, meaning files and directories touched, added or removed (`max_changed_files`), 1,024 directories of depth (`max_tree_depth`), 8,589,934,592 units of glob matching work per model (`max_glob_work`, R44), a 4,096-byte path, rename similarity 0.5, rename limit 1,000) have no flags.
- Exit codes: 0 success. 1 conservation failure (the model does not account for the whole diff). 2 usage or environment error: bad arguments, a revision that does not resolve to one commit, no merge-base, a repository that is refused (alternates, grafts, shallow, reftable, sha256) or cannot be read, or a change of more than 250,000 changed entries (files, and directories touched, added or removed), a path nested more than 1,024 directories or a path over 4,096 bytes, which is refused with no model and a message that points to `git diff` (R35, R38). `--help` prints this table.
- stdout holds only data (the model, the raw diff, the schema, or `conservation: ok (N files, M hunks, K not analyzed)`), and nothing is printed there until the model is complete and, for `check`, verified. stderr gets one provenance line once the model is built, then any error: `base=<oid> head=<oid> merge_base=<oid> rules=<oids> (explicit|from --base)`. If the rules config exists but is not applied (R42, R44), a second line follows: `config: <code> (built-in rules apply)`. A config over the blob cap prints `config: too_large (built-in rules apply)`, and a spent glob work budget prints `config: glob_work_exceeded (later files are t0)`.
- Every line on both streams is escaped. A tab prints as `\x09`. `raw` prints 1-based `@@` headers, like git.
- `raw` reads the two blobs of each file by the object ids in the model, size-capped, through `Repo::read_blob_capped`. It prints the diff of every file, including the files the model did not line-diff: a symlink, an LFS pointer, a file past the hunk cap or the diff budget gets a plain diff under a `# not analyzed: <reason>, plain diff` line, a binary file `Binary files differ` (only when its blob ids differ), a submodule its two commit ids, a `too_large` file the oid and size of each side, and a `bad_object` file the oids of its sides. It validates every hunk against its blobs before it writes the first byte, keeps those blobs (up to `max_total_diff_bytes`) and writes one file at a time from them, so each is read once (R37). The plain diffs have their own budget of printed bytes, decided before a blob is read, and their own bound on the lines they read (R36). If a file could not be shown in full (a plain-diff blob that cannot be read after output began, or a plain-diff bound spent), `raw` marks it in the output, prints the rest, and exits 2. A closed pipe exits 2 quietly.

## Reviewed state

ADR 0013. The store is a trait in `review-core`, implemented in `review-store` with `rusqlite` (bundled) and `rusqlite_migration`. The reviewer key comes from the tool's own config. The data directory is the platform data dir, outside any repo.

## Test strategy

Invariant tests exist from M0 and each is written first and seen to fail:

| Invariant | Test |
|---|---|
| I1 conservation | proptest over generated blob pairs written into a temp repo: every unit in one hunk, and old blob plus hunks gives new blob byte for byte. Fixture changed-path set matches scrubbed `git diff --name-status --no-renames`. Every load also checks tree completeness and the view's hunk-ID multiset (ADR 0009). |
| I2 never execute | Poisoned fixture (below) plus a Linux `strace -f -e trace=execve,execveat` run that sees exactly one exec: the engine. |
| I3 untrusted | Control and escape characters in names and content are escaped in text output. |
| I4 base rules | Config in head is ignored. Config in base is used. A head change to the config path is flagged. |
| I5 determinism | Two processes give byte-identical JSON. Snapshots match on both platforms. |
| I6 degradation | Fixtures for binary, submodule, symlink, LFS pointer, non-UTF-8 and too-large files. |
| I7 local-first | `cargo-deny` bans HTTP crates in `review-core`. |

**Fixtures.** A Rust test-support module builds repos in `target/` with `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1` and fixed author, committer and dates, then caches them by builder hash. About 14 fixtures: edit, move, rename, mode change plus edit, empty file, CRLF and missing final newline, whitespace, lockfile and generated, mechanical group with a deviant, governance plus config change, binary and submodule and symlink and LFS pointer, non-UTF-8, bidi characters, large file, poisoned.

**Poisoned fixture.** The repo config is written last, by a plain file write, so fixture building runs nothing. It sets `core.fsmonitor`, `core.hooksPath`, `filter.*.{smudge,clean,process}`, `diff.*.{textconv,command}`, `merge.*.driver`, `core.{sshCommand,pager,gitProxy,alternateRefsCommand}`, `credential.helper`, `protocol.ext.allow`, `core.askPass`, `diff.external`, `gpg.program`, `uploadpack.packObjectsHook`, `url.*.insteadOf`, and `include.path` and `includeIf` pointing at a file with the same keys. It also has `.git/info/attributes`, worktree and head `.gitattributes`, a replace ref, and `.gitmodules` with an `ext::` URL. Each payload touches a sentinel file. The sentinel is deleted before the engine runs and must not exist after. It is excluded from the git-oracle comparison.

**Corpus.** Fixtures are synthetic. Real changes run only on the owner's machine, by `task corpus`, from `~/.config/review-tool/corpus.toml` (outside the repo), never through `insta` and never in `task ci` or hosted CI. The runner builds the model and runs the conservation check in process. It prints one line for each change (the label, then `ok` or `FAILED` and a short fixed code) and a last line, and no path, revision, count, time or error text. It writes no report and no file (ADR 0029).

## Milestones

Each milestone ends with a pull request and a report of what was tested, what was not, known gaps and deviations. Work stops for the owner's go-ahead.

- **M0 skeleton.** M0a governance and infra (this PR). M0b fixtures, failing invariant tests, then the thin slice: isolated open, our own blob diff, units, hunks, a model where every hunk is `edit` and `code`, JSON with `schema_version` 0, config read from base.
- **M1 engine and CLI.** Full classification, tiers, flags, graph, cohorts, `not_analyzed`, schema output. Evidence includes a corpus run (public result: pass count only). Ask whether the M3 engine should come before the M2 UI.
- **M2 minimal UI.** Spike, then ADR, then store and UI: composition overview, cohort walkthrough as an outline with breadcrumb paths, hunk view with a one-hop panel, raw diff toggle on one key, not-analyzed list, counts of hunks never opened and marked unopened. Keyboard-first, VoiceOver, color-blind-safe, light, dark and high-contrast.
- **M3 governance view.** comrak AST with source positions. Clauses match by heading path plus similarity. Section and paragraph moves are found before sentence moves. Sentences split with `unicode-segmentation`. Clause classes (added, removed, strengthened, weakened, rescoped, reversed) label the wording change and show the modal words. They do not say the change is good or bad (P3). They come from a documented lexicon (`docs/lexicon.md`) of capitalized RFC 2119 words, "shall", "never", "always", "do not", and lower-case "must" and "should" at lower confidence ("should" at 500). Lower-case "may" is left out. The rule that fired is recorded. "Rescoped" means the condition or scope changed with the modal unchanged. "Reversed" means a polarity change at equal force ("MUST" to "MUST NOT"). Classes are computed for governance files only, and a class sits on a clause node: on the head node of a matched pair, or on an unmatched clause (ADR 0032, R107 to R110). Reference checks cover paths, ADR numbers, `task X` names and cargo aliases against the head tree and run nothing. A flag marks a rule edited together with code it governs.
- **M4 re-review.** Mirror, interdiff, carry-over with reasons, stale marking, stacked changes.
- **M5 GitHub read.** PR by URL or number, description, threads and check status, export draft comments as Markdown. Token order: `GH_TOKEN` or `GITHUB_TOKEN`, then `gh auth token` run with a working directory outside any reviewed repo. That call is the one allowed process spawn, in `review-github` only (ADR 0008).

## Dependencies

Checked 2026-12-18. Each is explained in the PR that adds it.

| Need | Crate | Note |
|---|---|---|
| Git | `gix` 0.91, `gix-diff` (blob feature) | pre-1.0, monthly releases; the workspace `rust-version` is the pinned toolchain, 1.100 |
| Parsing | `tree-sitter` 0.27 with python 0.25 and rust 0.24 grammars | grammars compile C at build time |
| Markdown | `comrak` 1.4, default features off. Deferred to the first part that reads a Markdown tree (ADR 0004, ADR 0022) | the default `cli` and `syntect-onig` features pull C code |
| Sentences | `unicode-segmentation` | rule-based |
| Graph | none (own code, ADR 0027) | M1.6 found `petgraph::algo::tarjan_scc` recursive; the earlier plan named petgraph 0.8 |
| Store | `rusqlite` 0.44 bundled, `rusqlite_migration` 2.9 | M2 |
| Schema | `schemars` `=1.2.3`, derive only (ADR 0028) | M1.7 |
| Tests | `proptest`, `insta` | |
| Gate tools | `cargo-deny`, `reuse`, `gitleaks` | |

`similar` 3.3 (Histogram plus `EditScript` move detection) is a candidate for M1 move detection. Prototype it on real diffs before depending on it.

## Left to the builder

File layout inside crates, error types, naming of internal modules, the proptest strategies, and the exact fixture contents, within the rules above.

## Deviations from the brief and spec in M0b

M0b shipped the thin engine slice. Where it differs from the brief, this spec or an ADR, and why:

- **Fixtures.** `tests/fixtures/` became the dev-only crate `review-testkit`, so core and CLI tests share one builder. There is no fixture cache, because a build takes milliseconds. The poisoned fixture's builder never deletes the sentinel: a test asserts it is absent, and deleting it would make that test empty. The head oid of the poisoned fixture depends on the build directory, because `.gitmodules` holds the payload path.
- **Line units.** They are implicit (ADR 0009): hunk ranges plus the blobs, with reconstruction as the proof.
- **Hunks and offsets.** Every file has at least one hunk, with zero-line hunks for files with no line changes or not analyzed. Model offsets are 0-based and `raw` prints 1-based. `rename_limit_exceeded` and `non_utf8` files keep their line hunks, and `rename_limit_exceeded` lists every added or deleted file (an over-approximation).
- **Identity.** The fingerprint layout is length-framed, includes the file modes, and the hunk id includes the group size. ADR 0013 is updated.
- **Rules and config.** `--rules` defaults to `--base` and the model records that (ADR 0010). `rules.oids` has one entry. The config file is not parsed, only its blob oid is recorded (M1). `config.reason` is a field the plan did not list.
- **Verifier.** ADR 0017. `cargo tree` assertions became `cargo-deny` bans.
- **Raw, budgets and rename search (final review).** `raw` shows degraded files as plain diffs and exits 2 when it could not show a file in full (ADR 0009). `Options.max_total_diff_bytes` and the reason `diff_budget_exceeded` bound the line-diff input, `Options.max_total_diff_lines` and `diff_work_exceeded` bound its work as a line count (R36), and `Options.max_changed_files` and `Options.max_tree_depth` refuse a change too big to model (R35, R38), counted while the tree diff is walked (ADR 0009, 0017). The rename search reads no blob over `max_blob_bytes`: an over-cap pair is an addition and a deletion, both `too_large`, and an exact rename of an over-cap blob is still found (ADR 0008). An LFS pointer is exactly the three canonical lines (ADR 0009). A file with the same blob on both sides (an exact rename, a mode-only change) is classified (binary, pointer, non-UTF-8, over the cap) and listed in `not_analyzed` like any other, and is not line-diffed (ADR 0009, R33).
- **CLI.** `--help` uses `after_help`, because `-h` ignores `long_about`. `raw` has no `--rules`. A tab prints as `\x09`, not `\t`. `raw` reads blobs through `read_blob_capped`, added to core for it.
- **I2 proof.** `exec-check` is not `platforms: [linux]`. The script prints `NOT VERIFIED` off Linux, and it counts every exec call-start, failed attempts included. The strace layer first ran on hosted Linux CI on 2026-12-20 (run 50572975792): all 26 positive controls fired and the check printed `ok`.
- **No empty model trait.** No placeholder trait or interface for a language model exists. `BACKLOG.md` parks it: the interface stays absent until a model is added, and P1 forbids one in v0.
- **Revisions.** The model records oids. Pinning them in a tool-owned mirror starts in M4 (ADR 0016), so a force-push can lose a revision until then.
