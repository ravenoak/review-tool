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
review-store   M2: SQLite behind a Store trait
review-ui      M2: shell chosen by the spike
review-mirror  M4: tool-owned bare mirror
review-github  M5: read-only API
```

`review-core` has no network, no UI and no HTML. Only `review-mirror` and `review-github` may fetch. Each crate is created in the milestone that needs it.

## The model

The model is a pure function of (base, head, merge-base, rule sources, analyzer version) (ADR 0012). The JSON has `schema_version`, the recorded oids, `units`, `hunks`, `cohorts`, `nodes`, `edges` and `not_analyzed`. Order is by content-derived ID.

**Units and hunks.** See ADR 0009. Hunk ID and fingerprint: ADR 0013. Hunks carry zero context lines.

**Classes.** Two axes, flags that only add attention, and a strict collapse rule: ADR 0011. Tiers: ADR 0005, rules source: ADR 0010. The config file is `.review-tool/config.toml`. In M0b only its oid is recorded. Its schema, with tier names and the replace-or-extend rule, is set by the M1 ADR. Until then the rule is: a base config extends the built-in defaults and never removes a top-tier path.

**Graph.** petgraph is used in memory only. The JSON emits its own nodes and edges, not petgraph's serialization.
- Node kinds: hunk, changed symbol, affected unchanged symbol, test, governance clause (M3), revision (M4).
- Edge kinds in M1: moved-from, same-edit-as, defines, uses, likely-covers, governs. M3 adds clause-level governs and supersedes between ADRs. M4 adds supersedes between revisions.
- Every edge has `provenance` (deterministic, approximate or inferred) and evidence spans (file and line range). Defines and uses come from tree-sitter tags by name and are approximate.
- Likely-covers uses tiers in order: path and name convention, then import reachability. It is never called "covers". No link reads "no known test (checked: tiers)".
- Governs: `AGENTS.md` and `CLAUDE.md` govern their directory subtree, plus explicit `[[governs]]` globs in the base config.

**Cohorts.** Connected components over hunk relations. Cycles condense into one node (SCC). Order is topological on defines to uses, with a deterministic tie-break.

**Not analyzed.** `not_analyzed[]` entries have a path and a reason: unsupported_language, parse_error, too_large, binary, submodule, symlink, non_utf8, lfs_pointer, parse_budget_exceeded, rename_limit_exceeded, hunk_cap_exceeded. Tree-sitter budgets use the progress callback. Blob size is read from the object header before the blob.

## CLI

`review-tool model --repo PATH --base REV --head REV [--rules REV]` prints the model as JSON. `raw` prints the raw diff with control characters escaped. `check` recomputes and verifies conservation. Exit codes: 0 pass, 1 conservation failure, 2 usage error. `--base` is the diff base. `--rules` names where rules are read from and defaults to `--base`. For a stack, pass the trunk root. The tool computes the merge-base and prints the base, head, merge-base and rule-source oids on every run (ADR 0010).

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

**Corpus.** Fixtures are synthetic. Real changes run only from `~/.config/review-tool/corpus.toml` (outside the repo), never through `insta`, with reports written outside the repo.

## Milestones

Each milestone ends with a pull request and a report of what was tested, what was not, known gaps and deviations. Work stops for the owner's go-ahead.

- **M0 skeleton.** M0a governance and infra (this PR). M0b fixtures, failing invariant tests, then the thin slice: isolated open, our own blob diff, units, hunks, a model where every hunk is `edit` and `code`, JSON with `schema_version` 0, config read from base.
- **M1 engine and CLI.** Full classification, tiers, flags, graph, cohorts, `not_analyzed`, schema output. Evidence includes a corpus run (public result: pass count only). Ask whether the M3 engine should come before the M2 UI.
- **M2 minimal UI.** Spike, then ADR, then store and UI: composition overview, cohort walkthrough as an outline with breadcrumb paths, hunk view with a one-hop panel, raw diff toggle on one key, not-analyzed list, counts of hunks never opened and marked unopened. Keyboard-first, VoiceOver, color-blind-safe, light, dark and high-contrast.
- **M3 governance view.** comrak AST with source positions. Clauses match by heading path plus similarity. Section and paragraph moves are found before sentence moves. Sentences split with `unicode-segmentation`. Clause classes (added, removed, strengthened, weakened, rescoped) label the wording change and show the modal words. They do not say the change is good or bad (P3). They come from a documented lexicon of capitalized RFC 2119 words, "shall", "never", "always", "do not", and lower-case "must" at lower confidence. The rule that fired is recorded. "Rescoped" means the condition or scope changed with the modal unchanged. Reference checks cover paths, ADR numbers, `task X` names and cargo aliases against the head tree and run nothing. A flag marks a rule edited together with code it governs.
- **M4 re-review.** Mirror, interdiff, carry-over with reasons, stale marking, stacked changes.
- **M5 GitHub read.** PR by URL or number, description, threads and check status, export draft comments as Markdown. Token order: `GH_TOKEN` or `GITHUB_TOKEN`, then `gh auth token` run with a working directory outside any reviewed repo. That call is the one allowed process spawn, in `review-github` only (ADR 0008).

## Dependencies

Checked 2026-12-18. Each is explained in the PR that adds it.

| Need | Crate | Note |
|---|---|---|
| Git | `gix` 0.91, `gix-diff` (blob feature) | MSRV 1.95, pre-1.0, monthly releases |
| Parsing | `tree-sitter` 0.27 with python 0.25 and rust 0.24 grammars | grammars compile C at build time |
| Markdown | `comrak` 1.4, default features off | the default `cli` and `syntect-onig` features pull C code |
| Sentences | `unicode-segmentation` | rule-based |
| Graph | `petgraph` 0.8 | in memory only |
| Store | `rusqlite` 0.44 bundled, `rusqlite_migration` 2.9 | M2 |
| Schema | `schemars` 1.2 | M1 |
| Tests | `proptest`, `insta` | |
| Gate tools | `cargo-deny`, `reuse`, `gitleaks` | |

`similar` 3.3 (Histogram plus `EditScript` move detection) is a candidate for M1 move detection. Prototype it on real diffs before depending on it.

## Left to the builder

File layout inside crates, error types, naming of internal modules, the proptest strategies, and the exact fixture contents, within the rules above.
