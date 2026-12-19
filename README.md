# review-tool

A local-first desktop lens for reviewing code and prose changes made at high volume by coding agents. It sits on top of git and GitHub. It is not an AI reviewer and gives no verdicts.

A raw diff strips out the relationships a reviewer needs: why a hunk exists, what depends on it, which rule governs it, what tests it. review-tool rebuilds those relationships with deterministic methods, removes clerical work, and leaves every judgment to you. Governance and design files (constitution, charter, AGENTS.md, ADRs) are treated as high-leverage changes.

**Status:** early. M0 (skeleton) is in progress. Nothing here works yet. The working name is `review-tool` and may change before any release.

## Design in one page

- Rust. A core library, a CLI that emits the review model as versioned JSON, and a UI shell.
- Version 0 uses no language models.
- It never runs code from the repository under review, treats all reviewed content as untrusted, and reads its rules from the base commit.
- Everything it shows adds up to exactly the raw diff.

Read [`CONSTITUTION.md`](CONSTITUTION.md) for the principles and invariants, [`docs/adr/`](docs/adr/) for decisions, and [`docs/superpowers/specs/`](docs/superpowers/specs/) for the design. [`BACKLOG.md`](BACKLOG.md) lists what is parked.

## Contributing

Read [`AGENTS.md`](AGENTS.md). Run `task ci` before opening a pull request. Sign off commits with `git commit -s`, which certifies the [Developer Certificate of Origin](DCO).

## Security

See [`SECURITY.md`](SECURITY.md).

## License

AGPL-3.0-or-later. See [`LICENSE`](LICENSE).
