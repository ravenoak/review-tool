# ADR 0004: M1 parses Python, Rust and Markdown

Status: Accepted, 2026-12-19

## Context
The first targets are agent-era repos: Python and Markdown, with some Rust. Each language adds tree-sitter queries and test-naming rules. Grammar crates compile C at build time, which is supply-chain surface.

## Options
1. Python and Markdown.
2. Python, Rust and Markdown.
3. Also Go and TypeScript.

## Decision
Option 2. Python and Rust use tree-sitter (grammar crates checked 2026-12-18: python 0.25, rust 0.24). Markdown uses comrak with default features off, from M1, so M3 reuses the same AST. TOML, YAML and JSON are classified by path only. Every other language gets a plain diff and an entry in `not_analyzed` (I6).

## Update
Updated: 2026-12-25, M1.3 (ADR 0022). comrak is deferred to the first part that reads a Markdown tree (M1.4 or M3). In M1.3 it would only add 14 crates, two licenses and an 8 MiB budget spent on a verdict that cannot fail, because comrak accepts any UTF-8. `.md` is `prose` or `governance` by path, so it never gets `unsupported_language` either. The comrak measurements stay in ADR 0022. Python and Rust parse verdicts are M1.3.

## Consequences
The tool can review its own Rust changes. Go and TypeScript changes show as plain diffs until added.

## Undo
Add a grammar crate and its query files. Each new language needs its own ADR line and fixtures.
