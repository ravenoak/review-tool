# ADR 0018: M0b rulings and later (R0 to R35)

Status: Accepted, 2026-12-19 (M0b). R34 and R35 added 2026-12-24 (M0 close-out).

## Context
M0b was built task by task, with an independent review after each task. The plan left some points open and was wrong or silent on others. Each point that review or an automated security scan raised got a numbered ruling, so the same question was not decided twice. Code comments, tests, ADRs 0008 to 0017 and the spec cite these numbers (`R5`, `R27`, and so on). Until now the list lived only in an untracked working file. This ADR is the record. The numbers are stable. Where a ruling is long in its source, this table keeps the decision and the reason.

## Options
1. Leave the numbers as private working notes. Rejected: a reader of the code cannot resolve them.
2. Replace each citation with prose. Rejected: 76 edits across code and docs for no gain, and the numbers are useful as short names.
3. Commit the list. Chosen.

## Decision
Each row is a decision in force. "Undo" says what changes if it is reversed.

| No. | Decision | Why | Undo |
|---|---|---|---|
| R0 | No change to the plan. | The pre-flight scan found nothing to rule on in the first item. | none |
| R1 | `reject_repo_local` is a `#[doc(hidden)] pub fn`. | Integration tests cannot see `pub(crate)`. | Make it `pub(crate)` and move its tests inline. |
| R2 | `review-testkit` exports `openable_scenarios()`, one registry of scenarios that `Repo::open` accepts. | One registry, not one list per test. | Per-test lists. |
| R3 | Every file unit has at least one hunk. A file with no line changes, or not analyzed, has exactly one hunk with all four numbers 0. A file never has both. | "Every unit is in exactly one hunk" (I1). | Consumers would then have to handle hunk-less files. |
| R4 | `LineHunk` and the model JSON use 0-based line offsets. `raw` prints 1-based `@@` headers. | Offsets index arrays. `raw` follows git. | Change both and the snapshots. |
| R5 | `hunk_fingerprint` takes a final `file_identity` argument. Zero-line hunks pass modes and oids, so a binary file changed to other content gets another fingerprint. | A reviewed mark must not carry to different content. | Deviates from ADR 0013's first wording. |
| R6 | `check_conservation` recomputes with `rules = Some(oid)` when `model.rules.explicit` is true, and `None` otherwise. In M0b `rules.oids` has exactly one entry. The merge-base config union is M1. | The check must reproduce the build from what the model records. | Recompute from refs. |
| R7 | No `unsafe`. Tests that need an environment variable re-run the test binary as a child. | I2 and the repo's rule. | Allow `unsafe` in tests. |
| R8 | `task exec-check` is part of `ci`. First ruled as `platforms: [linux]`. Task 9's scan changed it: the skip off Linux lives in `tests/exec_check/run.sh` and prints `NOT VERIFIED`. Hosted Linux CI must install `strace`. | Task skips a filtered task without a word. | Use `platforms: [linux]` and lose the message. |
| R9 | Property tests keep 512 cases and reuse one repo across cases. | Speed without fewer cases. | Fewer cases. |
| R10 | A task that adds a dependency updates `deny.toml` licenses and justifies it in the commit. | Supply-chain review. | none |
| R11 | Trap fixtures write their poisoned config last and run no git after it. Object ids are resolved before. | A trap that git can fire would fire during the build. | none |
| R12 | `Cargo.lock` is committed in Task 1. | The analyzer version hashes it. | none |
| R13 | Task 10 opens the PR against `main`. | Process. | none |
| R14 | Library docs come from context7 and versions are checked live. | Training data goes stale. | none |
| R15 | `escape_text` escapes every Cf, Zl, Zp and Default_Ignorable code point (Unicode 18.0, from a range table), as `\u{hex}`. The final wave added every Zs space separator except U+0020. | Trojan Source: invisible and bidi characters must not mislead in `raw`. Found by the security scan on Task 1. | Shrink the table. Over-inclusion is harmless. |
| R16 | The testkit exposes `git_changed_paths` (`-z`, `--no-renames`, a set of byte strings). `RepoBuilder::git` takes any `AsRef<OsStr>`. Oracle tests compare against it. | Git quotes odd paths; the oracle must compare bytes. | Compare names only. |
| R17, R17b | No test runs system git on a registry scenario unless `git_safe_scenarios()` lists it. The list is an allowlist. Traps are never listed. | A denylist forgets the next trap. | none |
| R18 | (a) Open with `core.commitGraph=false`. (b) Refuse repos with `info/grafts`. (c) Escape every error text that can carry repository bytes. | A forged commit-graph moved the merge base. Found by the security scan on Task 3. | none |
| R19 | `file_changes` validates `Options`: `rename_percentage` finite in 0.0..=1.0, `rename_limit` above 0. | gix treats a limit of 0 as unlimited. | none |
| R20 | The hunk id binds the group size: `hunk_id(fingerprint, ordinal, group_size)`. | If a new identical hunk appears, positions shift and a mark could land on another place. A stale mark is the safe direction. M2's store must record the group size. | Ordinal only (ADR 0013's first wording). |
| R21 | The fingerprint and id hash inputs are injective: every variable-length field has an 8-byte little-endian length frame, with line counts per block. | Bare NUL separators let content move bytes between fields unseen. | none |
| R22 | Every line hunk's identity includes the file modes, and not the oids. | `chmod` on an edited file must invalidate its marks. Oids change with any other hunk. | Drop modes. |
| R23 | `file_fingerprints` splits each blob once. | Per-hunk splitting is quadratic. | none |
| R24 | `apply_hunks` is never a validator. `validate_hunks` (checked arithmetic) runs first. | `apply_hunks` clamps, and a tampered model could make it emit hunks times blob size. | none |
| R25 | `file_identity` is built only by `line_file_identity` and `empty_hunk_file_identity`. Fingerprints come from `file_fingerprints` then `assign_ids`. | One construction site. | none |
| R26 | An oversized or unreadable rules-commit config is recorded on `config` (`source: builtin`, `reason: too_large`), not in `not_analyzed`. The `reason` field is omitted otherwise. | `not_analyzed` lists files of the diff only. Costs one optional model field. | Add a `not_analyzed` entry again. |
| R27 | `rename_limit_exceeded` and `non_utf8` files keep their line hunks. `max_hunks` counts line hunks only. | Those two are notes, not degradations. | none |
| R28 | `raw` is the plain-diff fallback for files the model did not line-diff. The model is unchanged. | I6: fall back to a plain diff. Found by the final review. | `raw` prints only a reason. |
| R29 | Rename search never reads a blob over `max_blob_bytes`. Only changes whose header size is within the cap enter fuzzy candidates. Over-cap blobs are plain add and delete, and exact renames pair by equal blob id with no read. | The final review found the search read over-cap blobs: gix-diff 0.71.0 skips its size threshold for rename blob reads (`src/blob/pipeline.rs:407-413`). | Some over-cap renames would be read. |
| R30 | `raw` validates all hunks, then streams per file. The model caches hunks by blob-id pair and has `Options.max_total_diff_bytes` (64 MiB) with the reason `diff_budget_exceeded`. | Memory and time bounds. | Remove the budget. |
| R31 | An LFS pointer is exactly the three canonical lines, byte for byte, under 1 KiB, LF only. No extension lines. One function serves the model and the verifier. | The first parse was spoofable (security scan, final review). A pointer with extension lines gets a text diff, which adds attention (P4). | none |
| R32 | The `raw` plain-diff budget charges rendered bytes, cache hits included, before reading. A file it skips counts as not shown and the run exits 2. | An uncharged cache hit multiplied output. A skip must not exit 0. | none |
| R33 | Files whose blob id is equal on both sides are read once under the cap and classified (binary, LFS pointer, non-UTF-8, too large). They are not line-diffed. | The first skip dropped their `not_analyzed` flags and broke P4. Found by the wave re-review. | none |
| R34 | A tree entry in the diff that lies about its object (a file or symlink mode that names a non-blob, or a directory mode that names a non-tree) degrades that file, not the run: reason `bad_object`, one zero-line hunk, listed in `not_analyzed`, shown in `raw` by its ids. The config path of the rules commit stays an error: a lying config entry, or a directory on the way to it that names a non-tree, returns `Error::Git` (the second is from the review of R34: `find_file` used to report "no file", which let the built-in rules in unseen). | One hostile commit must not stop the review of everything else in the range (issue #25). The lens adds attention and drops nothing (P4). Built-in rules in place of an unreadable config would change governance unseen (I4), so that path still fails. | Return `Error::Git` again for a lying entry in the diff: drop `bad_object`, the lenient tree store and the kind check in `analyze`. For the config directory: return `Found::Missing` from `find_file` again. |
| R35 | `Options.max_changed_files` (default 250,000, must be above 0) bounds the changed files. A change that lists more is refused with `Error::Usage` (exit 2, no model, no path in the text), by the engine, the verifier's own walk and the path list alike. It is counted while the tree diff is walked, in one visitor, and the walk stops when the count passes the limit, so at most the limit's records are kept. Counted: every entry the walk lists, before renames are paired (a rename counts twice), and every added or removed directory. Not counted: a modification of a directory by a directory where both objects really are trees. One where a side names a blob lies (R34), becomes a unit, and counts; it is told apart by the object header, as `entry_lies` does, and an unreadable header does not excuse it (the first version exempted all of them, and a hostile head carried any number past the limit; found by the security review). The message gives the limit and not the size, because the walk stops at the limit. | Measured: memory is linear in file entries, 2.2 to 3.0 KB each, so 1,000,000 files cost 2.1 to 3.0 GB, and the hunk cap did not help, because 995,000 of the 1,000,000 files were already zero-line units. Degrading would hold as many entries as building. Refusing hides nothing, because nothing is produced (P4), and the message names git diff as the way out (I6). | Raise the default, or add a summary unit later. |

Rulings without a number, each recorded in the PR body for M0b:
- A tree entry in file mode that names a non-blob makes `build_model` fail with `Error::Git`. It does not fall back to builtin rules. Reason: a corrupt object store is an honest failure, and silent builtin rules would change governance unseen. R34 narrows this: it now holds for the config path of the rules commit only. A lying entry in the diff degrades that file.
- The `exec-check` counts every exec call-start line, failed attempts included, and requires exactly one.

## Consequences
The numbers in code and docs resolve. A new ruling is added here in the same PR that cites it. Rulings made after M0b continue from R36.

## Undo
Delete this file and the citations lose their target. Each row names its own undo.
