# ADR 0015: Hosted CI mirrors a local merge gate

Status: Accepted, 2026-12-19

## Context
The repo is public, so standard hosted runners cost nothing. The owner's practice is that the local gate decides merges.

## Options
1. Local gate only.
2. Hosted CI that runs the same task on ubuntu and macOS.

## Decision
Option 2. `task ci` is the gate. The workflow lands in a follow-up PR to M0a. `.github/workflows/ci.yml` runs it on pull requests and on pushes to main, on ubuntu and macOS. Actions are pinned by commit SHA and tools by checksum. The workflow has read-only permissions. No hosted step may exist that the local gate lacks, except the Linux `strace` exec check, which needs Linux.

## Consequences
Cross-platform determinism is tested in CI. The pins need periodic updates.

## Undo
Delete the workflow. The local gate stays.
