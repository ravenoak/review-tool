# ADR 0001: Record decisions as short ADRs

Status: Accepted, 2026-12-19

## Context
Decisions here are costly to reverse (schema, config path, storage keys). Reviewers and agents need to find the reason behind each.

## Options
1. Decisions live in chat and commit messages.
2. One short ADR per decision in `docs/adr/`.

## Decision
Option 2. File name `NNNN-slug.md`. Sections: Status, Context, Options, Decision, Consequences, Undo. Keep each under about 20 lines. Cite sources inline. A new ADR supersedes an old one by naming it in Status; the old ADR is never edited except its Status line.

## Consequences
Small cost per decision. The tool can later parse these files (M3) in the same shape it expects from other repos.

## Undo
Stop writing ADRs. Old ones stay as history.
