# ADR 0013: Reviewed state, hunk identity and store IDs

Status: Accepted, 2026-12-19

## Context
M2 persists reviewed state and M4 carries it across revisions. If the key is built from line numbers, M4 would need a migration of real review history. GitHub's "viewed" and Critique reset marks when a file changes. Reviewable keeps them per file and revision, and drops old marks silently.

## Options
1. Mark files.
2. Mark hunks, keyed by a content fingerprint. Derive cohort status.

## Decision
Option 2.
- Fingerprint: sha256 of the old path, the new path, the removed bytes, the added bytes, and up to 3 unchanged lines on each side. Raw bytes, no normalization, no line numbers. The model hunk carries no context, so these lines are read from the blobs. A moved hunk or a changed neighbor line changes the fingerprint. Both err toward stale, never toward reviewed.
- Hunk ID: sha256 of the fingerprint and an ordinal that separates identical fingerprints in one file.
- Both are in the model from M0. M2 stores the fingerprint from day one.
- A cohort reads "reviewed" when all its hunks are. One key marks a whole cohort. A hunk marked without being opened is recorded as such and counted.
- Notes and draft comments are separate record types. Only drafts export.
- Store records use UUIDv7 IDs and a stable reviewer key from the tool's own config, never from a reviewed repo. UUIDs never appear in the model. This keeps a later merge across reviewers clean without building anything for teams.
- Carry-over across revisions (M4) shows its reason. It never carries a "base-only" hunk as reviewed.

## Consequences
Identical hunks in many files differ by path and ordinal. Ambiguity is measured on a multi-round change from the local corpus at M4.

## Undo
Change the fingerprint with a migration that keeps old keys alongside new ones.
