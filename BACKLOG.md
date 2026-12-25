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
- Fuzzy renames of files over the blob cap (1 MiB). Today such a pair shows as a deletion and an addition, both `too_large`, so nothing is hidden (R29). A search that scores a bounded prefix could pair them. Closed as not planned (issue #21).
- Co-change history as a third test-link tier. It needs a defined history window, because the result would otherwise depend on clone depth.

## Found during M0b

Tracked as GitHub issues labeled `m0b-followup` (#4 to #34, #40 and #41). Milestones M1 to M5 have their own issues labeled `milestone`. New findings go to issues, not here (P2 ideas stay in this file).
