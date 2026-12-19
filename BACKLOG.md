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
