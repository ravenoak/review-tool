# ADR 0012: Determinism and the analyzer version

Status: Accepted, 2026-12-19

## Context
I5 needs a cache key and a version stamp. A crate version alone misses a changed grammar patch, Unicode table, caps or default config.

## Options
1. Use the crate version.
2. Hash everything that can change output.

## Decision
Option 2.
- Analyzer version is the hash of `Cargo.lock`, `rust-toolchain.toml` (Unicode tables follow the toolchain), the serialized options (rename percentage and limit, caps, parse budget, lexicon version), the built-in config bytes, both `Cargo.toml` files that shape the build and `build.rs` (see the update), and a build-time hash of the `review-core` sources and query files. An engine edit therefore changes the version even when no dependency moved. Over-invalidating is the safe direction.
- Cache key: (base oid, head oid, merge-base oid, ordered rule-source commit oids or `builtin`, analyzer version).
- Caps: 1 MiB per file and 5,000 hunks. They are part of the options. Past the hunk cap, files fall back to file-level units (ADR 0009).
- Shallow repos are refused (ADR 0008), so no input depends on clone depth.
- Output uses ordered maps and sorted node insertion. The model JSON carries `schema_version`. It is `0` (unstable) until M2 consumes it, then frozen as `1`. After that the schema only grows by adding fields.
- Review-state records store the analyzer version and the config oid.
- Tests: two separate processes must produce byte-identical JSON, and snapshots must match on macOS and Linux.

## Consequences
Any dependency bump changes the analyzer version, and stored review state records which version produced it.

## Undo
None needed. Narrow the hash if cache misses cost too much.

## Update
Updated: 2026-12-19, M0b. `analyzer_version` is implemented in `crates/review-core/src/model/version.rs` and `build.rs`.

**What is hashed.** SHA-256 over eight inputs, in this order, each framed as an 8-byte little-endian length and then its bytes (issue #16 added the last three):
1. `Cargo.lock` at the workspace root.
2. `rust-toolchain.toml` at the workspace root.
3. The options as JSON: `max_blob_bytes`, `max_hunks`, `rename_percentage`, `rename_limit`, `max_total_diff_bytes`, `max_total_diff_lines`, `max_changed_files`, `max_tree_depth`, `max_glob_work`.
4. The built-in config: the exact text of `crates/review-core/src/builtin.toml` (M1.1; it was the constant `builtin-0` in M0b).
5. The hash `build.rs` computes over every file under `crates/review-core/src/`, by relative path and content, in sorted path order.
6. `crates/review-core/Cargo.toml`: gix feature flags change behavior and `Cargo.lock` does not record them.
7. The workspace `Cargo.toml`: build profiles.
8. `crates/review-core/build.rs`.

Inputs 6 to 8 are `include_bytes!` in `model/version.rs`, not folded into the `build.rs` hash: cargo rebuilds when they change, and the existing `version_of` tests cover them. The inputs the Decision names that do not exist yet (parse budget, lexicon version, query files) are not hashed. The length framing means a byte moved from one input to the next changes the version.

**What is not hashed.** The other crates (`review-cli`, `review-testkit`). They do not shape the model.

**Line endings.** The root `.gitattributes` pins every hashed file to LF (`eol=lf`): `Cargo.lock`, both `Cargo.toml` files, `rust-toolchain.toml`, `build.rs` and everything under `crates/review-core/src/`. A CRLF checkout therefore gives the same version. `.gitattributes` is a top-tier path (ADR 0005). The test `every_hashed_file_is_pinned_to_lf` finds the hashed files from the `include_bytes!` calls and the `src/` tree, and reads `.gitattributes` itself, with no git call. A new hashed file needs a rule or that test fails.

**Tests.** Two processes give byte-identical model JSON (`model_is_byte_identical_across_processes`, which also builds the same history in a second directory). Each input changes the version (`every_input_changes_the_version`), and so do the options. The snapshots in `review-cli` redact `analyzer_version` because it changes with every source edit. Only macOS has run the snapshots so far. Matching output on Linux waits for hosted CI.

**Model fields.** `revisions` records `base`, `head` and `merge_base`. `rules` records `explicit` and the rules commit oids, which in M0b is exactly one. The cache key in the Decision applies as written, with that single rules oid.

Updated: 2026-12-27, M1.7. `schema_version` is 1, and the shape is frozen as the Decision says: the schema only grows by adding fields. ADR 0028 says what that means in practice and how the schema is printed (`review-tool schema`). The word "until M2 consumes it" in the Decision is replaced by "until M1.7".
