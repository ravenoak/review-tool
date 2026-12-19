# ADR 0007: Working name and config path

Status: Accepted, 2026-12-19

## Context
The name appears in crate names, the CLI binary, the config path read from other repos' base commits, and the data directory. A rename after repos adopt the config path is costly.

## Options
1. Pick a final name now.
2. Keep `review-tool` as the working name and isolate where it appears.

## Decision
Option 2. Binary `review-tool` with the short alias `rvt`. Config is read from the base tree at `.review-tool/config.toml`, format TOML, and the file carries its own `version` key. If the file is absent, built-in defaults apply (ADR 0005). Rename before any crates.io publish. A rename keeps reading the old config path for one release.

## Consequences
Repos that adopt the config path early tie themselves to the working name until the rename release.

## Undo
Rename crates and binary. Add the new config path as the first choice and keep the old one as a fallback.
