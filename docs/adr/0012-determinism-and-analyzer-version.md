# ADR 0012: Determinism and the analyzer version

Status: Accepted, 2026-12-19

## Context
I5 needs a cache key and a version stamp. A crate version alone misses a changed grammar patch, Unicode table, caps or default config.

## Options
1. Use the crate version.
2. Hash everything that can change output.

## Decision
Option 2.
- Analyzer version is the hash of `Cargo.lock`, the serialized options (rename percentage and limit, caps, parse budget, lexicon version), and the built-in config bytes.
- Cache key: (base oid, head oid, merge-base oid, config source oid or `builtin`, analyzer version).
- Caps: 1 MiB per file and 5,000 hunks. They are part of the options.
- Output uses ordered maps and sorted node insertion. The model JSON carries `schema_version`. It is `0` (unstable) until M2 consumes it, then frozen as `1`. After that the schema only grows by adding fields.
- Review-state records store the analyzer version and the config oid.
- Tests: two separate processes must produce byte-identical JSON, and snapshots must match on macOS and Linux.

## Consequences
Any dependency bump changes the analyzer version, and stored review state records which version produced it.

## Undo
None needed. Narrow the hash if cache misses cost too much.
