# ADR 0003: Standalone public governance and a synthetic corpus

Status: Accepted, 2026-12-19

## Context
This repo is public and the changes the tool is meant for come from private repos. Real changes make the best tests, but their content must not leak. Counts, sizes, dates and categories can fingerprint a pull request too.

## Options
1. Make this repo private.
2. Standalone public repo. Synthetic fixtures only.
3. Standalone public repo. Synthetic fixtures plus a local-only manifest of real changes.

## Decision
Option 3. Governance files are written from the project brief alone: nothing vendored, no private repo named. Fixture repos are built by a script from invented content. Real changes are listed in a manifest outside the repo (`~/.config/review-tool/corpus.toml`). They are labeled C1, C2 and so on. Public evidence from them is limited to whether all of them pass conservation without a crash. No counts, sizes or dates. `task privacy` scans for private names before each PR.

## Consequences
The invariant tests see real shapes only on the owner's machine. CI cannot run the corpus.

## Undo
Add public repos to the fixtures, or move the repo private. A switch to private needs no history change. A later switch from a leaky history to public would need a scrub, so keep the denylist check.
