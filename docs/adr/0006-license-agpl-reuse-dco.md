# ADR 0006: AGPL-3.0-or-later, REUSE layout, DCO

Status: Accepted, 2026-12-19

## Context
The owner's other projects use AGPL-3.0. The brief allows a later team or server deployment. Public copyleft keeps a hosted fork's changes open.

## Options
1. AGPL-3.0-or-later.
2. Apache-2.0 OR MIT.
3. MPL-2.0.

## Decision
Option 1. Licensing is declared with a REUSE layout: `LICENSES/`, `REUSE.toml`, and `reuse lint` in the gate. Contributions are certified with the Developer Certificate of Origin (`git commit -s`). Dependencies must be AGPL-compatible, checked by `cargo-deny`.

## Consequences
Some organizations will not adopt AGPL code. The crates cannot be embedded in permissive projects.

## Undo
Relicense needs agreement of all contributors. Do it before outside contributions arrive.
