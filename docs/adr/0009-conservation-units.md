# ADR 0009: Conservation units and checks

Status: Accepted, 2026-12-19

## Context
I1 says everything shown adds up to the raw diff. That needs a precise unit. A pure rename, an empty file, or a mode change with an edit produces no diff lines, and CRLF or missing-final-newline changes vanish if line hashes drop the terminator. Two line-diff engines can align lines differently, so a line-by-line oracle against `git diff` would be flaky.

## Options
1. Line units only, checked against `git diff --histogram`.
2. File-level units plus line units, checked by reconstruction.

## Decision
Option 2.
- One file-level unit per tree change: status, old and new path, old and new mode, old and new oid.
- One line unit per diff line: file pair, side, line number, hash of the raw bytes including the line terminator.
- One line-diff engine: gix's imara-diff with Histogram.
- Invariants: every unit sits in exactly one hunk. Every hunk has exactly one change kind and one content kind, and sits in exactly one cohort. Applying the model's hunks to the old blob yields the new blob byte for byte. On our own fixtures the changed-path set matches `git diff --name-status --no-renames` run with a scrubbed environment (the poisoned fixture is excluded). Renames are asserted by hand-written fixture expectations, because rename scoring may differ from git's.
- Capped files, binary files, submodules, symlinks, LFS pointers and rename-limit skips are file-level units and appear in `not_analyzed`. Past the 5,000-hunk cap, the remaining files in path order become file-level units with reason `hunk_cap_exceeded`. Nothing is dropped.
- A file-level unit with no line changes (pure rename, mode change, empty file) becomes one hunk with no lines.
- On every load the model is recomputed and three checks run. (a) Per-file reconstruction, as above. (b) Tree completeness: a second tree diff with rename tracking off lists the changed paths, and the old and new paths named by file-level units must equal that set. (c) The hunk IDs across the shown, collapsed and grouped buckets must equal the model's ID set, each exactly once. On failure the raw diff opens with a banner.
- Hunks carry zero context lines in the model. The UI adds context.

## Consequences
The check does not depend on the diff algorithm, so a gix upgrade will not flake it.

## Undo
Change the unit in a new ADR and bump `schema_version`.
