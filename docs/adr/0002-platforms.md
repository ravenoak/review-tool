# ADR 0002: Platforms are macOS and Linux

Status: Accepted, 2026-12-19

## Context
The owner develops and reviews on macOS (Apple Silicon). The repo is public, so hosted runners are free. Windows adds path, line-ending and keychain cases to every invariant test.

## Options
1. macOS only.
2. macOS daily use, Linux tested in CI.
3. macOS, Linux and Windows.

## Decision
Option 2. CI runs the gate on ubuntu and macOS. Windows is not promised. The core stays portable: no platform calls in `review-core`.

## Consequences
Determinism snapshots must match across macOS and Linux. UI toolkits that need Windows packaging are not required.

## Undo
Add a Windows runner and fix what fails. Parked in `BACKLOG.md`.
