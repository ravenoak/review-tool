# ADR 0008: Git access without execution

Status: Accepted, 2026-12-19

## Context
Ordinary git commands run programs named in a repo's own config. A poisoned `core.fsmonitor` ran code under `git status` and `git diff` in several coding-agent tools ([report, Sept 2026](https://thehackernews.com/2026/09/malicious-git-configs-can-make-claude.html)). Reading gix 0.91 source (2026-12-18) showed three more traps:
- `open::Options::isolated()` still loads repo-local config.
- The diff and merge resource caches read attributes and drivers from the current index, so output changes with the checked-out branch and `*.py -diff` can turn code into "binary".
- Replace refs stay on unless turned off.

A spike on 2026-12-19 (25 tests, synthetic repos) added three findings:
- The config filter gates only gix's internal lookups and `trusted_program` style accessors. `config_snapshot().string(key)` still returns repo-local values, so our code must never read repo config values. The filter is a plain `fn(&Metadata) -> bool`.
- Rename detection needs gix-diff's `blob` feature, which pulls `gix-filter` and `gix-command` into the tree. They run a program only when an attribute selects a driver.
- A repo with `objects/info/alternates` is followed silently, even when isolated.

## Options
1. Shell out to a scrubbed `git`.
2. libgit2 through `git2`.
3. `gix`, locked down.

## Decision
Option 3.
- Open with `gix::open::Options::isolated()` plus `filter_config_section` rejecting every repo-local section, and `config_overrides(["core.useReplaceRefs=false"])`. Test the filter on its own.
- Refuse to open a repo that has `objects/info/alternates`, or that is shallow (a usage error, exit 2). gix cannot ignore alternates, and an outside object store would break determinism. A shallow boundary makes the merge-base depend on clone depth. Parked in `BACKLOG.md`.
- Rejecting repo-local config sections may hide `extensions.objectFormat` and `extensions.refStorage`. Fixtures with a sha256 repo and a reftable repo must either read correctly or exit 2, never misread.
- Never read repo-local config values in our code. The filter test uses `snap.plumbing().string_filter(key, &mut reject_repo_local)`.
- Never use gix's diff or merge resource caches (`diff_resource_cache`, `diff_tree_to_tree`, `Tree::changes()`). They read the index and `.gitattributes`. Call `gix_diff::tree_with_rewrites` with our own `gix_diff::blob::Platform`: empty attribute stack, no drivers, `Mode::ToGit`. Detect binary files with our own NUL-byte rule.
- Read blob size from the object header before reading the blob.
- Use `gix` with `default-features = false` and features `sha1` and `revision` only, plus `gix-diff` with its `blob` feature. For `review-core`'s dependency graph, `cargo-deny` bans reqwest, curl, hyper, openssl, rustls, native-tls, tokio, ssh2, `gix-credentials`, `gix-prompt`, `gix-merge`, and the `blocking-client` feature of `gix-transport`.
- The bans apply to `review-core` only. `review-mirror` and `review-github` (M4, M5) get their own lists and may use an HTTP or ssh client, with URLs taken from tool-held state.
- No `std::process::Command` in our crates (clippy `disallowed-methods`; test-support is exempt). The one exception is M5: `review-github` may run `gh auth token`, with a working directory outside any reviewed repo, behind a single commented `allow`.
- Because dependencies can spawn too, CI on Linux also runs the engine on a poisoned fixture under `strace -f -e trace=execve,execveat` and requires exactly one exec: the engine itself.

## Consequences
gix is pre-1.0 and releases monthly, so pin it and read release notes. Rename detection may differ slightly from git's, which is why tests check reconstruction rather than line-for-line agreement.

## Undo
Swap to `git2` behind the same internal module. libgit2 ignores textconv and filter drivers, but cannot filter repo-local config.

## Update
Updated: 2026-12-19, M0b. Where the shipped code differs from the text above:
- **More refusals.** `Repo::open` also refuses a repo with `info/grafts` and a repo that uses the reftable ref format, both as usage errors (exit 2). gix ignores grafts today, and the refusal pins that against a gix upgrade. A sha256 repo cannot be opened: the gix build has only `sha1`, so the open fails with `Error::Git` (exit 2) and nothing is misread. The linked-worktree layout is checked on gix's own common dir after the open.
- **Commit graph off.** The open also sets `core.commitGraph=false`. A commit-graph file is data the reviewed repo controls, and a forged one moved the merge base with no error. A test plants one.
- **Escaped errors.** Every error text that can carry repository bytes goes through `escape_text`, clipped to a fixed length.
- **Direct gix crates.** `gix-filter` and `gix-worktree` are named dependencies of `review-core`, only to build the attribute-free blob platform by hand.
- **exec-check as shipped.** `task exec-check` runs `tests/exec_check/run.sh`. It counts every line that starts an `execve` or `execveat` call, whatever the result, and requires exactly one per run, so a failed attempt (for example `git` not found) fails the check. It runs `model`, `raw` and `check` on the poisoned fixture. On a system that is not Linux it prints `NOT VERIFIED` and exits 0, so the strace layer of the I2 proof is untested there. On Linux without `strace` it fails. It is not `platforms: [linux]`, because Task then skips without a message. Only synthetic strace logs have exercised the parser so far.
