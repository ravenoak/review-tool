# ADR 0005: Default risk tiers

Status: Accepted, 2026-12-19

## Context
In agent-era repos, files that steer agents or gates change behavior as much as code. An agent that edits the gate can weaken what checks it. Tiers are path-based and come from base-branch config (I4).

## Options
1. Governance files only.
2. Governance plus agent config, gate files, dependency manifests and security files.

## Decision
Option 2. The built-in defaults put these in the top tier:
- governance: constitution, charter, `AGENTS.md`, `CLAUDE.md`, ADR and design-doc directories, the tier config itself;
- agent config: `.claude/**`, nested agent instruction files, skills, hook scripts, `.cursor/**`;
- CI and gate files: `.github/workflows/**`, `Taskfile.yml`, `Makefile`, pre-commit config, test config such as `pytest.ini` and `conftest.py`;
- dependency manifests (not lockfiles): `Cargo.toml`, `pyproject.toml`, `package.json`;
- security and policy files: `.gitleaks.toml`, `policy/**`, `LICENSE`, `REUSE.toml`, `CODEOWNERS`.

On a rename, a hunk takes the higher tier of its old and new path. A lockfile change that adds a new source or registry gets an attention flag, though lockfiles are not top tier.

## Consequences
More hunks sit at the top in repos that keep agent config in git. That is the point.

## Undo
Edit the base-branch config, or the built-in list, in a new ADR.
