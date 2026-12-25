# ADR 0017: The conservation verifier

Status: Accepted, 2026-12-19 (M0b)

## Context
ADR 0009 says every load recomputes the model and checks it against the raw diff. M0b implements that as `check_conservation` in `review-core` (`verify.rs`), behind `review-tool check`. The model it receives may be tampered or hostile, so the verifier must reject it without panicking and without allocating in proportion to numbers the model states. Code comments cite the M0b review rulings by number (R3, R6, R24, R27). Each is explained below. `apply_hunks` cannot be the check: it clamps hunks that are out of range, and a repeated hunk makes it emit that many copies of the new lines.

## Options
1. Recompute the model and compare. Simple, but it cannot say what is wrong, and an engine bug that is deterministic would pass.
2. Check the model against the repository with independent code first, then recompute.

## Decision
Option 2. The checks run in this order, cheap ones first. Every failure is `Error::Conservation` (exit 1) whose message starts with a stable code and then the position in parentheses.

1. **Options.** Invalid `Options` are `Error::Usage` (exit 2).
2. **Structure, no I/O.** `rules_oids` (not exactly one rules commit in M0b), `revision_format` (a revision that is not a full lowercase object id), `hunk_count` (more line hunks than `max_hunks`), `hunk_file_range`, `hunk_order`, `hunk_missing` (a file with no hunk), `hunk_zero_mix`, `hunk_duplicate_id`.
3. **Repository open and path set.** `Repo::open`, then a second tree diff with rename tracking off lists the changed paths. The model's paths come from `*_path_bytes_hex`. Codes: `path_hex`, `files_unsorted`, `path_duplicate`, `path_set` (the old and new paths of the file units must equal that set, compared as sets, not by count).
4. **Per-file blobs, with caps.** A blob's size is read from its object header and compared with `max_blob_bytes` before the blob is read. Codes: `mode_mismatch`, `special_file`, `blob_oid`, `blob_unreadable`, `blob_too_large`, `zero_line_changed`, `hunk_after_cap`, `cap_missing`, the hunk codes below, and `reconstruct`. Every file must have the modes and the objects that the plain two-tree diff (the one that lists the changed paths) holds for its own paths: the old side at its old path, the new side at its new path (`mode_mismatch`, `oid_mismatch`, F4). The oids are compared as text, so a model oid that does not parse is a mismatch too. This is what ties the oids of a file with no line hunks to the tree: nothing reads them, and a tree oid on a side would pass as a lie of the tree. The verifier looks for the lie (R34) before it takes a mode for a special file, as the engine does, and reads the mode by its type bits alone, as the tree walk does (F1). Paths that hold the same pair of blobs are checked once: the verifier keeps, per pair of blob ids, its own result (the hunks that rebuilt the text, or whether the bytes excuse a file with no line hunks), and skips a later path only for the same pair with the very same hunks (#22).
5. **Recompute, last.** `build_model` runs over the revisions the model records and the model must equal the result. This is the only check of fingerprints, ids, `not_analyzed` and `config`. The modes and oids of the files are checked against the tree before it, and the recompute checks them again as part of the fingerprints. The code is `recompute`, followed by the first top-level part that differs.

**Hunk validation.** `validate_hunks(old_lines, new_lines, hunks)` uses checked arithmetic and no allocation. A hunk list is valid when each hunk has lines (`hunk_empty`), lies inside its text (`hunk_range`, which also catches overflow), starts at or after the end of the previous hunk on both sides (`hunk_overlap`), and is followed by the same number of unchanged lines on both sides (`hunk_shift` between hunks, `hunk_tail` after the last). The checks are symmetric: swapped hunks pass against swapped counts. `check_conservation` calls `validate_hunks` before `apply_hunks`, and reconstructs forward (old to new) and backward (new to old). A test counts calls to `apply_hunks` and requires zero on repeated, inflated and extreme hunks. `apply_hunks` stays a pure builder, never a validator (R24).

**Zero-line hunks (R3).** Every file has at least one hunk. A file that has no line changes, or is not analyzed, has exactly one hunk with all four numbers 0. A file never mixes line hunks with a zero-line hunk (`hunk_zero_mix`). A zero-line file must really have no line changes: its two blobs hold equal bytes (a pure rename, a mode change, an added empty file), unless a reason lets the engine skip the diff. The verifier derives these reasons from the modes and the blobs with the engine's own rules: a symlink or submodule by mode, a blob over the cap, a binary file (a NUL in the first 8,192 bytes), an LFS pointer (the strict three-line form, R31, from the one shared function). Otherwise the code is `zero_line_changed`. A tree entry that lies about its object (`bad_object`, R34: a directory mode that names a non-tree, a file or symlink mode that names a non-blob) is derived from the mode and the object header the same way, with no read, and also passes as a zero-line file. A file with line hunks must not be a symlink or submodule (`special_file`).

**`diff_budget_exceeded` (R30).** A file with this reason is treated like `hunk_cap_exceeded`: the verifier accepts a zero-line hunk for a text file that changed, because the engine may have skipped the diff. The claim is then checked by the recompute, which rebuilds the budget. The order of the budget is checked without it (F5), like the order of the cap: after the first file that claims the budget, no file has line hunks (`hunk_after_budget`), and every later changed text file with none claims the budget (`budget_missing`; the cap cannot be spent once the budget is, because nothing is diffed any more, so a claim of the cap there is a mismatch too). Tamper tests show that a model that claims the reason for a file that the engine diffed, or for an LFS spoof that hides a real diff, fails (`recompute` or `zero_line_changed`).

**Exceptions (R27).** `rename_limit_exceeded` and `non_utf8` are notes, not degradations. A file with either reason keeps its line hunks. `max_hunks` counts line hunks only. So "listed in `not_analyzed`" does not mean "one zero-line hunk".

**Revisions (R6).** The recompute uses the full oids in the model, never ref names, and an oid check runs before any revision reaches the parser. With `rules.explicit` it passes the recorded rules oid, else it reads rules from `base`. A recorded revision that the repository does not hold is a usage or git error (exit 2), not a conservation failure. A missing blob is `blob_unreadable` (exit 1).

**No `Deserialize` on `Model` in M0b.** `check` takes revisions and builds the model itself, so no model text is parsed. A later `check` that reads a model file must: deny unknown fields, cap the input size before parsing, and require `to_json()` of the parsed model to equal the input bytes.

**The hunk cap (#4).** The cap cannot be derived from one file, because it depends on the files before it, so the claim `hunk_cap_exceeded` is read from the model. What the order of the files says about it is checked. The total of line hunks is within `max_hunks` (`hunk_count`, step 2). After the first file that claims the cap, no file has line hunks (`hunk_after_cap`), and every later changed text file with no line hunks claims the cap too, not the diff budget (`cap_missing`): the engine looks at the cap first. A tampered model is shown to fail each of these checks without the recompute (`independent_checks` in `verify.rs` runs steps 2 to 4 without it, for the tests).

## Known gaps
- Which file spends the cap, and the byte count of `diff_budget_exceeded`, need the line diff and the engine's ordered byte count. They are checked by the recompute only.
- `not_analyzed` is vouched for only by the recompute. A recompute that shares a bug with the engine would pass.
- The independent checks use reconstruction, so they do not depend on the diff algorithm (ADR 0009). They share the engine's line splitter, and the recompute runs the engine's own line diff.

## Consequences
Each failure names a code that tests pin. A model that is valid but not what the engine builds still fails at the recompute. The cost is that `check` builds the model twice: once for the CLI and once inside the check.

## Undo
Drop the independent checks and keep the recompute. This is cheaper and loses the stable codes for hostile models.
