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
- Refuse to open a repo that has `objects/info/alternates` (a usage error, exit 2). gix cannot ignore it, and an outside object store would break determinism. Parked in `BACKLOG.md`.
- Never read repo-local config values in our code. The filter test uses `snap.plumbing().string_filter(key, &mut reject_repo_local)`.
- Never use gix's diff or merge resource caches (`diff_resource_cache`, `diff_tree_to_tree`, `Tree::changes()`). They read the index and `.gitattributes`. Call `gix_diff::tree_with_rewrites` with our own `gix_diff::blob::Platform`: empty attribute stack, no drivers, `Mode::ToGit`. Detect binary files with our own NUL-byte rule.
- Read blob size from the object header before reading the blob.
- Use `gix` with `default-features = false` and features `sha1` and `revision` only. `cargo-deny` bans reqwest, curl, hyper, openssl, rustls, native-tls, tokio, ssh2, `gix-credentials`, `gix-prompt`, `gix-merge`, and the `blocking-client` feature of `gix-transport`.
- No `std::process::Command` in our crates (clippy `disallowed-methods`; test-support is exempt). Because dependencies can spawn too, CI on Linux also runs the engine on a poisoned fixture under `strace -f -e trace=execve` and requires exactly one exec: the engine itself.

## Consequences
gix is pre-1.0 and releases monthly, so pin it and read release notes. Rename detection may differ slightly from git's, which is why tests check reconstruction rather than line-for-line agreement.

## Undo
Swap to `git2` behind the same internal module. libgit2 ignores textconv and filter drivers, but cannot filter repo-local config.
