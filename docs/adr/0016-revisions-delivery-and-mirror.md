# ADR 0016: Revisions, force-pushes and the tool-owned mirror

Status: Accepted, 2026-12-19

## Context
Agents deliver work as one large PR, as stacked PRs, and by frequent force-pushes. A force-push drops the old head from the remote, so re-review (M4) can only compare revisions the tool kept. Writing refs into a reviewed repo would change a repo the tool must treat as read-only.

## Options
1. Write a ref per revision into the reviewed repo.
2. Keep a bare mirror the tool owns, in the platform data directory.

## Decision
Option 2, from M4. The mirror gets the commit objects and the base and head trees and blobs of each reviewed revision, copied in process from the local repo. M5 adds fetching `refs/pull/N/head` into the mirror over https or ssh. Remote URLs come from tool-held state. Local sources are copied, never fetched over `file://`. The tool never writes to a reviewed repo.

Interdiff (M4): for files the old-base to new-base change did not touch, diff the old-head blob against the new-head blob. For files it did touch, mark "base also changed: not carried forward" and show the full diff. Add a three-way merge only if a multi-round change from the local corpus needs it.

## Consequences
Until M5, the reviewer fetches PR heads by hand. Until a revision is pinned, it cannot be compared later.

## Undo
Write refs into the reviewed repo, which breaks the read-only rule and needs a new ADR.
