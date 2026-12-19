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
