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

## Update
Updated: 2026-12-19, M0b. Where the code differs from the text above:
- **Line units are implicit.** There is no list of line units. A hunk's ranges plus the two blobs name the lines, and reconstruction (old blob plus hunks gives the new blob byte for byte) proves that none is missing. Offsets in the model are 0-based line offsets and counts (`raw` prints 1-based headers, like git).
- **Every file unit has a hunk (zero-line hunks).** A file with no line changes, or one that is not analyzed, has exactly one hunk with all four numbers 0. A file never has both line hunks and a zero-line hunk. The verifier derives from the modes and blobs why a zero-line file may have different bytes (ADR 0017).
- **Two reasons keep their line hunks.** `rename_limit_exceeded` and `non_utf8` are notes, not degradations. A file with either keeps its line hunks. `rename_limit_exceeded` lists every added or deleted file when the search was cut short, which over-approximates the files that may be half of a rename. `max_hunks` counts line hunks only.
- **Check (c) has a model-side twin.** M0b has no shown, collapsed or grouped views, so it checks that hunk ids are unique (`hunk_duplicate_id`). The view-level multiset check arrives with the first view (M2).
- **A failed check exits 1.** There is no banner yet. `review-tool check` prints a stable error code (ADR 0017) and exits 1.
- **Oracle.** The fixture changed-path set is compared with `git diff -z --name-only --no-renames` (raw bytes, so odd names compare exactly), on scenarios listed as git-safe by the testkit.
- **`raw` shows every degraded file (final review, C1, R28).** A zero-line hunk plus `not_analyzed` is how the model says a file was not line-diffed, and `raw` must still show that file's change (I6). For a symlink, an LFS pointer, a file past the hunk cap or the diff budget, `raw` prints a plain diff of the two blobs with a `# not analyzed: <reason>, plain diff` header. A binary file prints `Binary files differ` only if its blob ids differ, and a pure binary rename prints only the rename line. A submodule prints `# submodule <old|none> -> <new|none>`, a `too_large` file prints the oid and size of each side, and neither is read. `raw` prints every hunk range after validating all of them against the blobs, before the first byte is written (R30). A line diff of the plain-diff kind has its own budget, charged in printed bytes and decided before the blobs are read (R32). A file that `raw` could not print in full is marked in the output (`# not shown: ..` or `# not analyzed: <reason>, plain diff skipped: the raw diff budget is spent`), and the command then exits 2. The marker is never the only trace of the file: the model and `check` still list it.
- **A new reason: `diff_budget_exceeded` (R30).** `Options.max_total_diff_bytes` (default 64 MiB, must be above 0, part of `analyzer_version`) bounds the bytes the line diff reads over the whole model, old plus new, once per distinct pair of blob ids. After the first pair that would pass it, every file that has line changes degrades like `hunk_cap_exceeded`: one zero-line hunk, listed in `not_analyzed`. Paths that point at the same two blobs are diffed once and counted once.
- **An LFS pointer is exactly three lines (R31).** `is_lfs_pointer` is one function, shared by the model and the verifier. It accepts only `version https://git-lfs.github.com/spec/v1`, `oid sha256:<64 lowercase hex>` and `size <canonical decimal that fits u64>`, each ended by LF, nothing after, under 1 KiB. A pointer with an extension line (`ext-0-..`) is not accepted and gets a text diff: a loose test let a script that begins with those words skip its diff. Real pointers with extension lines are therefore shown as text, which adds attention and never removes it.
- **`check` prints the counts.** `conservation: ok (N files, M hunks, K not analyzed)`, so a run that degraded files does not read as a clean run.
- **Rename candidates are bounded (R29).** See ADR 0008. A fuzzy rename of two over-cap files is a `too_large` deletion and a `too_large` addition.
- **Files with equal blob ids are classified, not diffed (R33).** An exact rename or a mode-only change has the same blob on both sides, so no line diff runs and no hunks are computed. The blob is still read once under the cap and classified like any other pair: a binary, an LFS pointer or a non-UTF-8 file keeps its `not_analyzed` entry, and an over-cap blob is `too_large` from its header. Plain text with equal ids has no entry and stays "no line changes". The equal-id skip added in the first change of this wave dropped these entries; that broke P4 (attention is only added) and was corrected. The diff budget is not charged for equal ids, the size cap is.
