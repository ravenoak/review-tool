# ADR 0021: Content kind, the renamed change kind and the character and marker flags

Status: Accepted, 2026-12-25 (M1.2)

## Context
ADR 0011 gives each hunk two axes (change kind and content kind) and flags that only add attention. M1.1 emitted `edit`, `code` and two flags. M1.2 makes the content kind real, adds `renamed`, and emits the flags that come from the text of a change: `bidi`, `zero_width`, `control`, `claims_generated` and `lockfile_new_source`. A head can write a line, a marker or a lockfile, so all of it is hostile input. The rules are in ADR 0018 (R45 to R50). This ADR holds the detail and the bounds.

## Options
Content kind:
1. Keep the spec's five values. READMEs and docs stay in `code`, which is wrong for a view that sorts by kind.
2. Add `prose`. Chosen.

Flags from text:
1. Scan every line of both sides. A removed line cannot mislead a reader of the new text, and it doubles the work.
2. Scan only the added lines of a hunk (the new side). Chosen.

A claim of `generated`:
1. A head marker changes the content kind. A head could then collapse logic by adding a line. Rejected (ADR 0011).
2. A head marker only adds the flag `claims_generated`. Chosen.

## Decision
- **Content kind (R45, R46).** `ContentKind` is `governance`, `test`, `config`, `generated`, `lockfile`, `prose` or `code`, serialized in snake_case. The first match wins, in this order:
  1. `generated`: a `generated = [...]` glob of the rules commit. Config globs are case-sensitive.
  2. `lockfile`: the built-in `t3` lockfile names, matched exactly (case-sensitive, as the tier is).
  3. `governance`: the built-in governance names and directories (`CONSTITUTION*`, `CHARTER*`, `AGENTS.md`, `CLAUDE.md` at any depth, a `.claude` or `.cursor` directory anywhere, `.review-tool/**`, `docs/adr/**`, `docs/**/specs/**`) and any `[[governs]].doc` of the config.
  4. `test`: a `tests`, `test` or `__tests__` directory, `conftest.py`, `test_*.py`, `*_test.py`, `*_test.rs`, `*.test.*`, `*.spec.*`.
  5. `config`: the extensions `.toml`, `.yaml`, `.yml`, `.json`, `.ini`, `.cfg`.
  6. `prose`: `.md`, `.rst`, `.txt`, `.adoc`.
  7. `code`.

  The governance and test name rules use the same ASCII fold and the same map of filesystem folds as the tier (R40, `FOLDS_TO_ASCII`), so a head cannot rename `AGENTS.md` into another spelling and drop the kind. A rename takes the kind of its new path, and a deleted file the kind of its old path. A hunk has its file's kind.
- **Tier is independent (R47).** The tier comes from ADR 0020 and does not depend on the kind: `conftest.py` is `t0` and `test`. No flag changes a tier, a kind or whether a hunk is listed.
- **The meter (R44 extended).** The `generated` globs and the `[[governs]]` docs are matched against the path that names the kind, so they cost work: each glob costs `(wildcards + 1) * (path_len + 1)` units, charged to the same `WorkMeter` after the tier globs, in the same pass. The claims of the head `.gitattributes` (R49) are charged the same way, for a path that has a new side. When the meter is spent, that file and every later file get tier `t0`, the built-in kind for the path (no config glob, no `.gitattributes` claim), the flag `config_error` and `config.error = glob_work_exceeded`. The verifier recomputes the kind with the same function, meter and order. A kind that differs is `content_kind_mismatch`.
- **Change kind `renamed` (ADR 0011).** `ChangeKind` is `edit` or `renamed`. A hunk is `renamed` only when its file's status is `renamed`, both oids are present and equal, both modes are present and equal, and the hunk has no lines. A rename with edits keeps its line hunks as `edit`. A mode change, a type change, a copy and a rename with no lines but different blobs (a fuzzy rename that the diff budget stopped) are `edit`. `renamed` is a label only. M1 collapses nothing: the hunk stays listed, in any tier (test `renamed_t0_hunk_is_still_listed`). The verifier derives the change kind from the model's own file fields (`change_kind_mismatch`).
- **Added lines only (R48).** The character flags and the `@generated` marker are computed from the added lines of the hunk (its new side). A removed line is not scanned: the reader sees the new text. A hunk with no lines (a pure rename, a mode change, a file the diff did not read) has no character flags. A file the model did not line-diff (binary, too large, over a budget) has none either: nothing was read.
- **Character flags (R48).** One pass over each added line, bytes that are not UTF-8 skipped (the file is already `non_utf8`). The line ending is not a character: a trailing LF, or CR and LF, is not flagged, and a CR anywhere else is a `control`.
  - `bidi`: U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069.
  - `control`: the C0 controls except tab and line feed, DEL, the C1 controls, U+2028 and U+2029.
  - `zero_width`: every other code point of `ESCAPE_RANGES` (the table behind `escape_text`: Cf and Default_Ignorable) that is not a space separator.
  - The space separators (Zs: U+00A0, U+1680, U+2000 to U+200A, U+202F, U+205F, U+3000) are escaped by `escape_text` but are not flagged. They show as a gap, and look-alike spaces are for `confusable`, which M1.2 does not emit (issue #67). A test compares `char_flags` with `escape_text` for every code point, so the two cannot drift.
- **`claims_generated` (R49).** The flag is set on a hunk when an added line holds `@generated` (case-sensitive, anywhere in the line) and the line is within the first 40 lines of the new file, or when the head `.gitattributes` claims the new path. The attributes file is the one at the root of the head commit. It is read as data and never as a rule (I4): the rules commit's copy is not consulted. It is read with the blob cap `max_blob_bytes` (over it, or a symlink, a directory or an unreadable entry: no claims, no error). At most its first 2,000 lines are used. A line is a glob and attributes separated by white space. A glob over 256 bytes or with more than 8 wildcards, one that is quoted or negated, a comment and a macro are skipped. The attribute `linguist-generated` or `linguist-generated=true` claims, and `-linguist-generated`, `!linguist-generated` and any other value (`=false`) do not. The last matching line wins, and within a line the last mention. Globs are case-sensitive. Git's attribute machinery is never run. A deleted file has no new path, so no claim. The flag changes nothing else: a governance file with `@generated` keeps its tier, its kind and its hunks.
- **`lockfile_new_source` (R50, as ruled for M1.2).** Only a file named `Cargo.lock` is parsed. Both sides are parsed with `toml` and the `source` strings of the `package` tables compared. The flag is set when the tool cannot prove there is no new source: the new side does not parse; or the old side does not parse and the new side has a source (every source of the new side is then new; a new side with no source has nothing new); or both parse and the new side has a source the old side lacks. An added file is compared with an empty old side. A file with no new side (a deletion) is not flagged. The flag is on every hunk of the file. It is a label: it changes no tier and no kind, a parse failure never fails the model, and the size is capped by `max_blob_bytes` (a blob over the cap is not read and is `too_large`). The first plan flagged nothing on a parse failure. That let a head hide a new source by making the file unparsable, so the ruling replaced it. **Gap:** other lockfile names (`package-lock.json`, `yarn.lock` and the rest) are labeled `lockfile` and `t3`, but their sources are not inspected (issue #66). A test pins this (`other_lockfile_formats_are_not_inspected_yet`).
- **The verifier.** Step 5 compares the flags of each hunk exactly (`flags_mismatch`). The content flags are computed in step 4 from the blobs the verifier reads for the file, with the same functions as the engine (`hunk_content_flags`, `lock_new_source`, `read_head_attrs`), and joined to the path flags. A model that drops a flag the lines earn, or adds one they do not, fails. Messages hold codes and positions, never text of the model.
- **Bounds.** The head `.gitattributes` read: `max_blob_bytes` and 2,000 lines, with glob bounds as for a config. The `@generated` scan: the first 40 lines of the new file. The character scan: linear in the added lines, which the diff budgets (R30, R36) bound. The `Cargo.lock` parse: the blob cap, and a parse that fails flags. Measured in a release build: a 957,780-byte hunk of 20,000 lines scanned in 4.6 ms, a single 1 MiB line in 4.4 ms, two 1,000,020-byte lockfiles parsed in 18 ms, and 2,000 attribute globs of the slowest shapes tried against a 4,004-byte path in 167 to 192 ms (2.6 to 3.0 ns per charged unit, so the meter's units are a fair proxy).
- **`confusable`.** ADR 0011 lists it. M1.2 does not emit it: it needs the UTS #39 table and a generator (issue #67, proposal M1.2b).

## Consequences
Models now show `prose`, `governance`, `lockfile`, `generated`, `test` and `config` where M1.1 showed `code`, and the flags a reviewer needs to open a hunk at once. A head that hides a character, claims generated output or adds a source to a lockfile gets attention and loses nothing. The cost: a second read of the head attributes, a `Cargo.lock` parse for a lockfile hunk, and a line scan of every added line.

## Undo
Drop a flag by removing its code and the row in ADR 0018. Go back to `code` for all hunks by making `content_kind` return `Code` and dropping the verifier check.
