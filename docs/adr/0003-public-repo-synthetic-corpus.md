# ADR 0003: Standalone public governance and a synthetic corpus

Status: Accepted, 2026-12-19

## Context
This repo is public. The repos the owner reviews are private. The owner's governance standards are private too. Real changes make the best tests, but their content must not leak. Even per-change counts can fingerprint a pull request.

## Options
1. Make this repo private and join the owner's governance framework.
2. Standalone public repo. Synthetic fixtures only.
3. Standalone public repo. Synthetic fixtures plus a local-only manifest of real changes.

## Decision
Option 3. Governance files are written from the project brief alone: nothing vendored, no private repo named. Fixture repos are built by a script from invented content. Real changes are listed in a manifest outside the repo (`~/.config/review-tool/corpus.toml`). They are labeled C1 to C6. Public evidence from them is limited to "N of 6 pass conservation, no crash". `task privacy` scans for private names before each PR.

## Consequences
The invariant tests see real shapes only on the owner's machine. CI cannot run the corpus.

## Undo
Add public repos to the fixtures, or move the repo private. A switch to private needs no history change. A later switch from a leaky history to public would need a scrub, so keep the denylist check.
