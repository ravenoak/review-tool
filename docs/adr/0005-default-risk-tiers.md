# ADR 0005: Default risk tiers

Status: Accepted, 2026-12-19

## Context
In agent-era repos, files that steer agents or gates change behavior as much as code. An agent that edits the gate can weaken what checks it. Tiers are path-based and come from base-branch config (I4).

## Options
1. Governance files only.
2. Governance plus agent config, gate files, dependency manifests and security files.

## Decision
Option 2. The built-in defaults put these in the top tier:
- governance: `CONSTITUTION.md`, `CHARTER.md`, `AGENTS.md`, `CLAUDE.md` (any directory), `docs/adr/**`, `docs/**/specs/**`, and the tier config `.review-tool/**`;
- agent config: `.claude/**`, nested agent instruction files, skills, hook scripts, `.cursor/**`;
- CI and gate files: `.github/workflows/**`, `Taskfile.yml`, `Makefile`, pre-commit config, test config such as `pytest.ini` and `conftest.py`, and the files that enforce I2 and I7: `deny.toml`, `clippy.toml`;
- build and toolchain files: `.cargo/config.toml`, `build.rs`, `rust-toolchain.toml`, `.gitattributes`, `.gitmodules`;
- dependency manifests (not lockfiles): `Cargo.toml`, `pyproject.toml`, `requirements*.txt`, `package.json`;
- security and policy files: `SECURITY.md`, `.gitleaks.toml`, `policy/**`, `LICENSE`, `REUSE.toml`, `CODEOWNERS`.

A base config extends these defaults and never removes a built-in top-tier path. On a parse error or an unknown version the built-ins apply and a `config_error` flag is raised. Tiers below the top are defined in the M1 ADR.

On a rename, a hunk takes the higher tier of its old and new path. A lockfile change that adds a new source or registry gets an attention flag, though lockfiles are not top tier.

## Consequences
More hunks sit at the top in repos that keep agent config in git. That is the point.

## Undo
Edit the base-branch config, or the built-in list, in a new ADR.

## Update
Updated: 2026-12-25, M1.1. Tiers below the top are defined by ADR 0020 (R40). They are `t0` (this list) to `t3`. A path no glob matches is `t2`, and the built-in `t3` is the known lockfile names. A base config may raise any path, and may lower only a path no built-in glob matches, so the list above is a floor. The "config_error" flag on a parse error or unknown version is R42. The built-in top-tier globs match with ASCII case folded, because macOS and Windows checkouts are case-insensitive (R40). A path with a character that a filesystem folds to ASCII (U+017F, U+212A, the ligatures U+FB00 to U+FB06) is matched a second time with that character replaced, so `\u{17F}ECURITY.md` counts as `SECURITY.md` (ADR 0020, R40). Four paths join the top tier (ADR 0020): `.github/actions/**` (composite actions run in CI like workflows), `.github/dependabot.yml`, `renovate.json` and `.github/renovate.json`; `.github/CODEOWNERS` was already covered by `CODEOWNERS`. A `.claude`, `.cursor` or `.cargo/config.toml` below the root counts too. Not all of `.github/**`: issue templates would be noise.
