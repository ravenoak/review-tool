# ADR 0012: Determinism and the analyzer version

Status: Accepted, 2026-12-19

## Context
I5 needs a cache key and a version stamp. A crate version alone misses a changed grammar patch, Unicode table, caps or default config.

## Options
1. Use the crate version.
2. Hash everything that can change output.

## Decision
Option 2.
- Analyzer version is the hash of `Cargo.lock`, `rust-toolchain.toml` (Unicode tables follow the toolchain), the serialized options (rename percentage and limit, caps, parse budget, lexicon version), the built-in config bytes, and a build-time hash of the `review-core` sources and query files. An engine edit therefore changes the version even when no dependency moved. Over-invalidating is the safe direction.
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
Updated: 2026-12-19, M0b. `analyzer_version` is implemented in `crates/review-core/src/model.rs` and `build.rs`.

**What is hashed.** SHA-256 over five inputs, in this order, each framed as an 8-byte little-endian length and then its bytes:
1. `Cargo.lock` at the workspace root.
2. `rust-toolchain.toml` at the workspace root.
3. The options as JSON: `max_blob_bytes`, `max_hunks`, `rename_percentage`, `rename_limit`.
4. The built-in config: the constant `builtin-0` until M1 has real built-in rules.
5. The hash `build.rs` computes over every file under `crates/review-core/src/`, by relative path and content, in sorted path order.

The inputs the Decision names that do not exist yet (parse budget, lexicon version, query files) are not hashed. The length framing means a byte moved from one input to the next changes the version.

**What is not hashed.** `crates/review-core/Cargo.toml`, the workspace `Cargo.toml`, `build.rs` itself, and the other crates (`review-cli`, `review-testkit`). A change to feature flags or to `build.rs` alone does not change the version unless it also changes the lockfile or a file under `src/`. Known gap. Closing it means adding those files to the build-time hash.

**Line endings.** The repo has no `.gitattributes`. A checkout that converts line endings (CRLF) changes the bytes of `Cargo.lock` and of the sources, so the version differs between such a checkout and the usual one. That over-invalidates, which is the safe direction. Known gap: add `* -text` or an explicit attributes file to pin it, or hash the files with line endings normalized.

**Tests.** Two processes give byte-identical model JSON (`model_is_byte_identical_across_processes`, which also builds the same history in a second directory). Each input changes the version (`every_input_changes_the_version`), and so do the options. The snapshots in `review-cli` redact `analyzer_version` because it changes with every source edit. Only macOS has run the snapshots so far. Matching output on Linux waits for hosted CI.

**Model fields.** `revisions` records `base`, `head` and `merge_base`. `rules` records `explicit` and the rules commit oids, which in M0b is exactly one. The cache key in the Decision applies as written, with that single rules oid.
