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
- Invariants: every unit sits in exactly one hunk. Every hunk has exactly one change kind and one content kind, and sits in exactly one cohort. Applying the model's hunks to the old blob yields the new blob byte for byte. On our own fixtures the file-level list matches `git diff --name-status -M` run with a scrubbed environment (the poisoned fixture is excluded).
- Capped files, binary files, submodules, symlinks, LFS pointers and rename-limit skips are file-level units and appear in `not_analyzed`.
- On every load the model is recomputed and checked. The view also checks visible + collapsed + grouped = model hunk count. On failure the raw diff opens with a banner.
- Hunks carry zero context lines in the model. The UI adds context.

## Consequences
The check does not depend on the diff algorithm, so a gix upgrade will not flake it.

## Undo
Change the unit in a new ADR and bump `schema_version`.
