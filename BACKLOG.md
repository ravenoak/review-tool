# Backlog

Ideas parked on purpose (P2). Nothing here is scheduled. Move an item into scope only through an ADR.

## Not in v0 (named in the brief)

- CI artifact ingestion (JUnit, lcov, SARIF).
- Mutation testing.
- Guard-change detection beyond the M3 flag.
- Any language model. If one is ever added, embeddings come first, then small local models, never for verdicts. The model interface stays absent until then.
- Write-back to GitHub (posting comments).
- Multi-user features, a server deployment, plugin systems, dashboards.

## Parked during planning

- Windows support.
- Repos that use `objects/info/alternates` (for example `git clone --shared`). v0 refuses them (ADR 0008).
- GitHub Enterprise hosts.
- Review order choices beyond dependency order: largest first, tests first.
- Typed analysis of agent-config JSON (for example permission allowlists). In v0 it gets a line diff and a top-tier badge only.
- Clause-level analysis for non-Markdown specs.
- Fuzzing the tree-sitter parsers. Parsing in a child process of the tool's own binary.
- A third token source (OS keychain) for GitHub.
- cargo-nextest, cargo-vet.
- Team use: shared review state and merge. Store IDs are already globally unique (ADR 0013).
- Measuring whether cohort ordering improves what reviewers find. The research shows position bias, but outcome gains are unproven.
- Measuring static test-link precision on a labeled sample.
- Co-change history as a third test-link tier. It needs a defined history window, because the result would otherwise depend on clone depth.

## Found during M0b

- Verifier: check the `hunk_cap_exceeded` claim for files without line hunks directly (total line hunks within the cap, none after the first capped file), and check the modes of zero-line files against the repo. Today only the recompute does (ADR 0017).
- File-input `check`: read a model file, with `deny_unknown_fields`, an input size cap, and `to_json()` equal to the input bytes (ADR 0017).
- `raw`: escape a leading combining mark from a full Mn and Me table. The current list is block-based and misses marks such as Thai and Devanagari vowel signs.
- Keep the generator script for the `escape_text` Unicode table in the repo. Only a comment in `text.rs` records where the table came from.
- More execution vectors in the poisoned fixture: `gpg.ssh.program`, `gpg.x509.program`, `core.editor`, `sequence.editor`, `ssh.variant`, `remote.*.uploadpack`, `alias.*=!cmd`, `difftool` and `mergetool` commands, `.gitmodules` `update=!cmd`, `includeIf` `onbranch` and `hasconfig`, `core.attributesFile`, `core.worktree`. The engine reads none of them.
- Name `config.source` for the rules commit when `--rules` is explicit, for example `rules`. Today it says `base` (ADR 0010).
- The poisoned fixture's head oid depends on the build directory, because `.gitmodules` holds the payload path. Use a relative `ext::` path, or document it.
- Split `crates/review-testkit/src/scenarios.rs` (over 1,000 lines), starting with the poisoned scenario.
- No bound on the number of changed files. A diff of a million files builds a model with a million file entries and hunks, and `raw` walks them in two passes. Memory and time grow with the file count. The hunk cap counts line hunks only, the diff budget counts bytes, and the rename limit bounds only the rename search. A cap on files (a new reason, a new `Options` field) needs a decision on what the model says for the files past it.
- `empty_hunk_file_identity` is not injective over arbitrary strings (`None` and `Some("")`, a colon inside an oid). It is safe with hex oids. Take an `ObjectId` or length-frame the parts (ADR 0013).
- The I3 scale test for `raw` runs on a thread with a 10 second timeout. The model and the other scale tests do not yet, so a quadratic regression there hangs the run instead of failing it.
- A test of fingerprint carry-over inside one file: insert an earlier hunk, and see that an untouched hunk's fingerprint is still in `file_fingerprints`.
- `analyzer_version` does not hash `crates/review-core/Cargo.toml`, the workspace `Cargo.toml` or `build.rs`, and there is no `.gitattributes`, so a CRLF checkout changes the hash of `src/`. Hash those files or add `* -text` (ADR 0012).
- `not_analyzed` entries carry a path but no file index or path hex, so a join to `files` relies on `escape_text` being injective. `Model` has no `Deserialize`; a file-input `check` needs one.
- Independent checks for the `hunk_cap_exceeded` and `diff_budget_exceeded` claims, and for the modes of zero-line files. Today only the recompute vouches for them (ADR 0017).
- Core errors are escaped twice: a backslash shows doubled. Escape clap and CLI text once and print core messages as they are.
- Trap-list export: the `git_safe_scenarios` test checks trap names by prefix. Its message should say "add to `git_safe_scenarios`, or to `is_trap` if it runs a program".
- Unicode boundary tests for `escape_text` (U+0080, U+009F, U+00A0, a truncated tail, invalid bytes then valid) and a generator script for its table kept in the repo.
- `raw` marks a file it could not read after output began (`# not shown`) and keeps going. It cannot take the whole run back, because stdout has started. Reading every blob twice (once to validate, once to print) is the price of failing early. A copy of each blob kept between the passes would remove the second read, at the cost of memory.
- Rename search: a fuzzy rename of two over-cap files is shown as a deletion and an addition, both `too_large`. A rename search that scores big blobs from a bounded prefix could find them, with a rule for what the score means (R29).
- `check_conservation` reconstructs every path on its own. Paths that share a pair of blob ids are read and checked again each time, so `check` on 200 paths with one pair takes about 2.7 s where the model takes 0.6 s. A cache keyed by the pair, as the model has, would remove it.
- `pair_big_exact` in `changes.rs` compares `class(mode)` of a deletion and an addition that hold the same blob id. The tracker's own exact pass does the same, so the check is dead in practice. Remove it or add a test that reaches it.
- Commit messages of the M0b final-review wave call the findings C1 and C2. `AGENTS.md` uses C1, C2 and so on for corpus changes, so the labels collide. This branch's commit messages cannot be rewritten; later messages use F1, F2 for review findings.
