# review-tool

A local-first desktop lens for reviewing code and prose changes made at high volume by coding agents. It sits on top of git and GitHub. It is not an AI reviewer and gives no verdicts.

A raw diff strips out the relationships a reviewer needs: why a hunk exists, what depends on it, which rule governs it, what tests it. review-tool rebuilds those relationships with deterministic methods, removes clerical work, and leaves every judgment to you. Governance and design files (constitution, charter, AGENTS.md, ADRs) are treated as high-leverage changes.

**Status:** early. The M0 engine slice (M0b) is implemented. The working name is `review-tool` and may change before any release.

What runs today, from `crates/review-cli` (the binary is `review-tool`, with the short alias `rvt`):

```sh
review-tool model --repo PATH --base REV --head REV [--rules REV]   # the review model as JSON
review-tool raw   --repo PATH --base REV --head REV                 # the raw diff, control characters escaped; degraded files as plain diffs
review-tool check --repo PATH --base REV --head REV [--rules REV]   # rebuild the model and verify that it adds up to the diff
review-tool schema                                                  # the JSON Schema of the model JSON (schema_version 2, unstable until M3.5)
```

The model covers the diff from the merge-base of `--base` and `--head` to `--head`. Every hunk is `edit` and `code`. `check` exits 0 on success, 1 if the model does not account for the whole diff, and 2 for a usage or repository error. `raw` also exits 2 if it could not show a file in full (it marks that file in its output and prints the rest). The design is in [`docs/superpowers/specs/`](docs/superpowers/specs/), and ADR 0017 describes the check.

Not done yet: classification, tiers and flags, the graph and cohorts, a config parser (only the config file's blob id is recorded), the UI, the store, and GitHub access. The Linux `strace` layer of the never-execute proof (`task exec-check`) runs in hosted CI. On macOS it prints `NOT VERIFIED`. Known gaps and follow-up work are issues labeled `m0b-followup`. The ruling numbers (`R5`, `R27`) cited in code and ADRs are listed in ADR 0018.

## Design in one page

- Rust. A core library, a CLI that emits the review model as versioned JSON, and a UI shell.
- Version 0 uses no language models.
- It never runs code from the repository under review, treats all reviewed content as untrusted, and reads its rules from the base commit.
- Everything it shows adds up to exactly the raw diff.

Read [`CONSTITUTION.md`](CONSTITUTION.md) for the principles and invariants, [`docs/adr/`](docs/adr/) for decisions, and [`docs/superpowers/specs/`](docs/superpowers/specs/) for the design. [`BACKLOG.md`](BACKLOG.md) lists what is parked.

## Contributing

Read [`AGENTS.md`](AGENTS.md). Run `task ci` before opening a pull request. It needs [Task](https://taskfile.dev), the Rust toolchain in `rust-toolchain.toml`, `cargo-deny`, `reuse` and `gitleaks`, and on Linux `strace`. It runs formatting, clippy, the tests, the exec-check self-test and check, `cargo deny`, and the license and secret scans. `cargo deny` fetches the advisory database, so `task ci` needs network access. Sign off commits with `git commit -s`, which certifies the [Developer Certificate of Origin](DCO).

## Security

See [`SECURITY.md`](SECURITY.md).

## License

AGPL-3.0-or-later. See [`LICENSE`](LICENSE).
