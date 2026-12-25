# ADR 0019: Dependency and CI maintenance

Status: Accepted, 2026-12-24

## Context
`gix` and its sibling crates are pinned with `=`. Actions are pinned by commit SHA and tools by checksum. Nothing prompted an update, and a new advisory could appear with no push to trigger `task deny` (issue #32). ADR 0008 depends on gix's exact behavior, so a gix bump is a security-relevant change.

## Options
1. Update by hand when someone remembers.
2. Dependabot for crates and actions, plus a scheduled advisory run.
3. Option 2, plus caches for the cargo registry and target directory in hosted CI.

## Decision
Option 2.
- `.github/dependabot.yml` opens at most five update pull requests a month per ecosystem (cargo, github-actions). The `gix` and `gix-*` crates are one group, so they move in one pull request.
- A gix pull request is merged only after the spike checks in `docs/superpowers/plans/2026-12-19-m0b-gix-spike-findings.md` are re-run, the poisoned-fixture positive controls fire and `task exec-check` is `ok` on Linux. The pull request body records that.
- `.github/workflows/advisories.yml` runs `task deny` every Monday and on demand. It is the task the local gate runs, so no hosted step lacks a local twin (ADR 0015). The repo is public, so runner minutes are free.
- No cache action. A full run takes about four minutes, and a cache action is another supply-chain dependency.
- Every update pull request runs the normal gate and is merged by a person with the local `--no-ff --signoff` merge.

## Consequences
Pins move once a month, in reviewable steps. A failing weekly run is a signal to open an issue.

## Undo
Delete the two files. The pins stay where they are.
