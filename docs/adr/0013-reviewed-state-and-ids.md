# ADR 0013: Reviewed state, hunk identity and store IDs

Status: Accepted, 2026-12-19

## Context
M2 persists reviewed state and M4 carries it across revisions. If the key is built from line numbers, M4 would need a migration of real review history. GitHub's "viewed" and Critique reset marks when a file changes. Reviewable keeps them per file and revision, and drops old marks silently.

## Options
1. Mark files.
2. Mark hunks, keyed by a content fingerprint. Derive cohort status.

## Decision
Option 2.
- Fingerprint: sha256 of the old path, the new path, the removed bytes, the added bytes, and up to 3 unchanged lines on each side. Raw bytes, no normalization, no line numbers. The model hunk carries no context, so these lines are read from the blobs. A change to the hunk, or to one of its up to 3 old-blob context lines on either side, changes the fingerprint. An edit in the new blob at least one unchanged line away does not, and shows as its own new hunk. Both err toward stale, never toward reviewed.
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

## Update
Updated: 2026-12-19, M0b. M0b implemented the fingerprint and the id (`crates/review-core/src/id.rs`). The layout below replaces the wording in the Decision section where they differ. Reasons are the M0b review rulings R5 and R20 to R23. Code comments cite those numbers, and each is explained below.

**Fingerprint.** Lowercase hex SHA-256 over these fields, in order. `u64` is 8 bytes, little endian. Every variable-length field carries its length. Lines are raw bytes with their terminators. Nothing is normalized and no line number is hashed.
1. Old path: one byte, `0x00` if absent or `0x01` if present, and for a present path a `u64` length and the bytes. The new path follows the same way. An absent path differs from an empty one.
2. Removed block: a `u64` line count, a `u64` byte length, then the bytes of `old[old_start .. old_start + old_len]`.
3. Added block: the same, from `new[new_start .. new_start + new_len]`.
4. Context before: the same block form, for up to 3 lines of the old blob right before the removed lines (fewer near the start of the file).
5. Context after: the same, for up to 3 lines of the old blob right after the removed lines.
6. File identity: a `u64` length and the bytes (below).

**File identity.**
- A line hunk: `"{old_mode:o}:{new_mode:o}"`, with an empty string for an absent mode, for example `100644:100755`. The modes are in every line hunk, so a chmod makes every hunk of the file stale (R22). Oids are left out on purpose: an oid changes when any other hunk of the file changes, which would end hunk-level carry-over.
- A hunk with no lines (a pure rename, a mode change, a file that is not analyzed; all four numbers 0, no content read): length-framed (issue #13), in this order, `u64` being 8 bytes little endian. First the modes text `"{old_mode:o}:{new_mode:o}"` (empty string for an absent mode) as a `u64` length and the bytes. Then the old oid and the new oid, each as one byte (`0x00` if absent, `0x01` if present) and for a present oid a `u64` length and its bytes (lowercase hex, R5). With no line content to tell versions apart, the oids do it. Without them, a binary file changed to other content would keep one fingerprint. The first layout joined these parts with colons: an absent oid equalled an empty one, and a colon inside an oid moved a boundary. The framing replaced it before any mark was stored, and it changed the fingerprint and id of every zero-line hunk (the `mixed` CLI snapshot, two hunks).

**Hunk ID.** Lowercase hex SHA-256 over the fingerprint text (`u64` length, then the 64 hex characters), the ordinal (`u64`) and the group size (`u64`). The ordinal counts earlier hunks in the same file with the same fingerprint. The group size is how many hunks in that file have it, this one included (R20). Without the group size, adding an identical hunk would leave the earlier ids alone, and a mark could land on a different place. With it, every id in the group changes, so the mark goes stale. Stale is the safe direction.

**Why length framing (R21).** A scan of the first draft found that bare NUL separators are not injective: content that holds NUL bytes (binary, UTF-16) can move a NUL between the removed and added sides without changing the hash. Length framing makes the input injective for any bytes. The number of context lines is part of the framing, so a line moved between a block and its context also changes the hash. Tests pin each case.

**The context rule.** Context lines come from the old blob only, up to 3 on each side. They can include a neighbouring hunk's removed lines. A change that leaves a hunk's removed and added lines and its old-side context alone, such as an edit in `new` at least one unchanged line away, leaves its fingerprint unchanged. So a changed neighbour line changes the fingerprint only when it is one of those old-blob lines. A hunk that shifts because lines were added above it keeps its fingerprint, since no line number is hashed. A hunk moved into different surroundings changes it through the context. No test yet pins carry-over inside one file.

**Cost.** `file_fingerprints` splits each blob once and computes every hunk of a file in time that does not depend on the file's size (R23). Ids of identical hunks change when another identical hunk appears.

**For M2.** The store records the group size when it records a mark, and treats a changed group size as stale.

Updated: 2026-12-25, M1.4 (ADR 0023). The change kind label (`moved`, `whitespace_only`, `mechanical`, `edit`, `renamed`) and `confidence_milli` are not inputs to the fingerprint or the id (R61). A hunk keeps its id when its label changes, so a reviewed mark does not go stale because the engine learned a new label.

Updated: 2026-12-26, M1.5a (ADR 0024, R68). Edges are not an input to the fingerprint or the id. A `moved_from`, `same_edit_as`, `deviates_from` or `governs` edge does not change a hunk's id, so a reviewed mark stays valid when an edge appears or goes. A doc node has its own id: the lowercase hex SHA-256 over the domain `gov1` and the path bytes, each part framed by its length as a little-endian `u64`, the same framing as above. Hunks are nodes by their `id` and are not repeated in `nodes`. The two id spaces cannot collide, because a hunk id is a hash over other fields.
