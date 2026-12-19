# ADR 0008: Git access without execution

Status: Accepted, 2026-12-19

## Context
Ordinary git commands run programs named in a repo's own config. A poisoned `core.fsmonitor` ran code under `git status` and `git diff` in several coding-agent tools ([report, Sept 2026](https://thehackernews.com/2026/09/malicious-git-configs-can-make-claude.html)). Reading gix 0.91 source (2026-12-18) showed three more traps:
- `open::Options::isolated()` still loads repo-local config.
- The diff and merge resource caches read attributes and drivers from the current index, so output changes with the checked-out branch and `*.py -diff` can turn code into "binary".
- Replace refs stay on unless turned off.

## Options
1. Shell out to a scrubbed `git`.
2. libgit2 through `git2`.
3. `gix`, locked down.

## Decision
Option 3.
- Open with `gix::open::Options::isolated()` plus `filter_config_section` rejecting every repo-local section, and `config_overrides(["core.useReplaceRefs=false"])`. Test the filter on its own.
- Ignore `objects/info/alternates`, or report it.
- Never use gix's diff or merge resource caches. Build our own `gix_diff::blob::Platform` with no attributes and explicit options. Detect binary files with our own NUL-byte rule.
- Turn off unneeded gix features (merge, network, credentials) in `review-core`. `task ci` asserts this with `cargo tree -e features`.
- No `std::process::Command` in our crates (clippy `disallowed-methods`; test-support is exempt). Because dependencies can spawn too, CI on Linux also runs the engine on a poisoned fixture under `strace -f -e trace=execve` and requires zero execs.

## Consequences
gix is pre-1.0 and releases monthly, so pin it and read release notes. Rename detection may differ slightly from git's, which is why tests check reconstruction rather than line-for-line agreement.

## Undo
Swap to `git2` behind the same internal module. libgit2 ignores textconv and filter drivers, but cannot filter repo-local config.
