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
- Never use gix's diff or merge resource caches (`diff_resource_cache`, `diff_tree_to_tree`, `Tree::changes()`). They read the index and `.gitattributes`. Run the tree diff and the rename tracker with our own `gix_diff::blob::Platform`: empty attribute stack, no drivers, `Mode::ToGit`. (M0b final review: not through `gix_diff::tree_with_rewrites`, see the update.) Detect binary files with our own NUL-byte rule.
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
- **sha256 and reftable stay refused.** Decided 2026-12-24 (issue #31): neither is supported through v0. Supporting sha256 needs the gix `sha256` feature and a second object-id width in the model and in ADR 0013's ids. Reftable needs a gix ref backend that is not in the build. Nobody reviews such repositories yet (P2). The refusal tests stay. Reopen on a real need, with a new ADR.
- **Commit graph off.** The open also sets `core.commitGraph=false`. A commit-graph file is data the reviewed repo controls, and a forged one moved the merge base with no error. A test plants one.
- **Escaped errors.** Every error text that can carry repository bytes goes through `escape_text`, clipped to a fixed length.
- **Direct gix crates.** `gix-filter` and `gix-worktree` are named dependencies of `review-core`, only to build the attribute-free blob platform by hand.
- **exec-check as shipped.** `task exec-check` runs `tests/exec_check/run.sh`. It counts every line that starts an `execve` or `execveat` call, whatever the result, and requires exactly one per run, so a failed attempt (for example `git` not found) fails the check. It runs `review-tool model`, `raw`, `check` and `check --rules`, and `rvt model`, on the poisoned fixture. On a system that is not Linux it prints `NOT VERIFIED` and exits 0, so the strace layer of the I2 proof is untested there. On Linux without `strace` it fails. It is not `platforms: [linux]`, because Task then skips without a message. Only synthetic strace logs have exercised the parser so far.
- **The rename search reads no blob over the cap (R29).** `tree_with_rewrites` hands every candidate blob to the blob pipeline, and the pipeline skips its size threshold when it scores renames (gix-diff-0.71.0 `src/blob/pipeline.rs:407-413`). A 400 MiB file renamed with an edit was read in full, and held with its partner, before the model checked a cap. `changes.rs` now records the plain tree diff (`gix_diff::tree` with a `Recorder`) and drives `gix_diff::rewrites::Tracker` itself, with the same options (similarity 0.5, limit 1,000, copies off, empty files not tracked) and the same attribute-free platform. A blob mode whose header size (`find_header`, no read) is over `max_blob_bytes` never enters the tracker: it is a plain addition or deletion, and `too_large` in the model. An addition and a deletion that hold the same over-cap blob id are paired as an exact rename, with no read. Directory renames, which `tree_with_rewrites` inferred and `file_change` dropped, are no longer built. `DiffStats` says if the search left out a big file that had a possible partner (`rename_search_skipped_over_cap`) and the size of the biggest blob it read (`largest_rename_read`, never above the cap). A fuzzy rename of two over-cap files is therefore shown as a deletion and an addition, both `too_large`: attention is added, nothing is hidden.
- **Refused alternative.** A store wrapper that returns empty data for big blobs would make two unrelated big files look identical to the scorer.
- **Reduced trust keeps gix's allocation limit (issue #45).** gix limits every object allocation to 16 MiB when a repository is owned by another user. `read_blob` therefore fails with `Error::Git` for a blob over 16 MiB there, even under a raised `max_blob_bytes`. Known and accepted. We tried `gitoxide.objects.allocLimitIfReducedTrust=0` and dropped it: our cap checks blob headers only, so gix's limit is the only bound on a commit or a tree in such a repository. The default cap is 1 MiB and no CLI flag raises it, so nothing reaches this today. Tests force `Trust::Reduced` (`Repo::open_enforcing_trust`, hidden) and pin the bounded failure, a normal blob that still reads, and our cap at both trust levels. Revisit if a bound on trees and commits of our own is added.
