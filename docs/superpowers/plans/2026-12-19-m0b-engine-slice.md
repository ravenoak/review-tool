# M0b: invariant tests and the thin engine slice

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Cargo workspace whose `review-tool model|raw|check` commands turn any two commits into a conserved, deterministic, never-executing, versioned JSON model where every hunk is `edit`/`code`, with every integrity invariant covered by a test that failed first.

**Architecture:** `review-core` opens repos through hardened gix, lists file changes with gix's tree rewrite tracker and an attribute-free blob platform, line-diffs with Histogram, and assembles a `Model`. `check_conservation` recomputes and verifies it. `review-cli` is a thin shell. `review-testkit` (dev-only) builds synthetic repos with a scrubbed git environment.

**Tech Stack:** Rust 1.100 (edition 2024, MSRV 1.95), gix 0.91 + gix-diff 0.71, serde/serde_json, sha2, clap, thiserror; dev: proptest, insta, tempfile. Gate tools: cargo-deny, reuse, gitleaks.

**Spec:** `docs/superpowers/specs/2026-12-19-review-tool-design.md`. ADRs 0008, 0009, 0010, 0012, 0013 bind this plan. Verified gix API facts: `docs/superpowers/plans/2026-12-19-m0b-gix-spike-findings.md` (the appendix). Read both before Task 3.

## Global Constraints

- Public repo: no private names, invented fixture content only. Run `task privacy` before every PR.
- Commit email is the repo-local noreply address. Use `git commit -s`. Commit the failing test, then the code that passes it, in separate commits.
- Never weaken, skip or delete a test. A test and the code it covers change in one commit only if the message says so.
- No `std::process::Command` in `review-core` or `review-cli`. Only `review-testkit` and test files may use it, with `#![allow(clippy::disallowed_methods)]`.
- `gix`: `default-features = false`, features `sha1` and `revision`. Pin `=0.91.0`; `gix-diff =0.71.0` with `blob`, `sha1`.
- Never call `diff_resource_cache`, `diff_tree_to_tree` or `Tree::changes()`. Never read repo-local config values.
- Caps (in `Options`, defaults): 1 MiB per blob, 5,000 hunks, rename similarity 0.5, rename limit 1000.
- Model JSON: `schema_version` is `0`. Ordered output only. Paths and text are escaped with `escape_text`.
- Exit codes: 0 pass, 1 conservation failure, 2 usage or open error.
- Explain every new dependency in the commit that adds it (use, license, maintenance, build-time code).

## Review Focus

Inputs the spec implies but no invariant names. Each has a test in the task that owns it.

1. A repo with `objects/info/alternates`, or a shallow repo (`shallow` file in the common dir): refuse with exit 2 (Task 3).
2. `--base`/`--head` that look like options (`-h`, `--upload-pack=x`): rejected, nothing runs (Task 3).
3. An annotated tag as `--base` or `--head`: peel to the commit (Task 3).
4. Unrelated histories, so no merge-base: clear error, exit 2 (Task 3).
5. File names with newline, ESC or invalid UTF-8 bytes: JSON stays valid, `raw` output has no raw control bytes (Tasks 1, 8).
6. `base == head`: empty model that passes the check (Task 6).
7. A sha256 or reftable repo: the repo-local config filter may hide `extensions.*`. The tool reads it correctly or exits 2, never misreads (Task 3). The spike did not cover these.
8. `--base` is a stack parent holding a weakened config: `--rules` names the trunk and wins. Without `--rules`, the model says the rules came from `--base` (Tasks 6, 8).

## Verified gix facts the tasks rely on

- `gix::open_opts(path, Options::isolated().filter_config_section(f).config_overrides(["core.useReplaceRefs=false"]))`. `f` is a plain `fn(&gix::config::file::Metadata) -> bool`: `meta.source.kind() != gix::config::source::Kind::Repository`.
- `config_snapshot().string(k)` is unfiltered. Test with `snap.plumbing().string_filter(k, &mut f)`.
- Tree diff: `gix_diff::tree_with_rewrites(lhs: TreeRefIter, rhs: TreeRefIter, &mut blob::Platform, &mut gix_diff::tree::State, &repo.objects, for_each, tree_with_rewrites::Options { location, rewrites })`. Drop changes whose mode is a tree. Rewrite `similarity: None` = exact.
- Limit exceeded when `Outcome::num_similarity_checks_skipped_for_rename_tracking_due_to_limit > 0`.
- The attribute-free platform (copy this):
  ```rust
  let attrs = Attributes::new(Default::default(), None, attributes::Source::IdMapping, Default::default());
  let stack = gix_worktree::Stack::new("", State::AttributesStack(attrs),
      gix_worktree::glob::pattern::Case::Sensitive, Vec::new(), Vec::new());
  Platform::new(platform::Options { algorithm: None, skip_internal_diff_if_external_is_configured: false },
      Pipeline::new(pipeline::WorktreeRoots::default(),
          gix_filter::Pipeline::new(Default::default(), object_hash, Default::default()),
          Vec::new(), pipeline::Options::default()),
      pipeline::Mode::ToGit, stack)
  // use gix_worktree::stack::{State, state::{Attributes, attributes}}; gix_diff::blob::{Platform, platform, Pipeline, pipeline}
  ```
- Line diff: `InternedInput::new(old, new)` (byte tokens keep the `\n`), `Diff::compute(Algorithm::Histogram, &input)`, `diff.hunks()` with `before`/`after` ranges, all re-exported at `gix::diff::blob`. It asserts length below `i32::MAX`.
- Peel with `.object()?.peel_to_commit()`: `rev_parse_single("v1")` on an annotated tag returns the tag id. `merge_base` is `Repository::merge_base(a, b) -> Result<Option<Id>>`.
- A gitlink entry (mode 160000) has an oid that is not in the object store: check the mode before `find_object` or `find_header`.
- `find_header(id).size()` gives blob size without reading it.

## File structure

```
Cargo.toml  rust-toolchain.toml  clippy.toml  rustfmt.toml  deny.toml          workspace and gate config
crates/review-core/src/{lib,error,text,repo,changes,linediff,id,model,verify}.rs
crates/review-core/AGENTS.md
crates/review-core/tests/{open,changes,linediff,model,conservation,never_execute}.rs
crates/review-cli/src/{lib.rs, main.rs, bin/rvt.rs}   crates/review-cli/tests/cli.rs
crates/review-testkit/src/{lib.rs, scenarios.rs, bin/fixture.rs}    dev-only, publish = false
corpus/manifest.example.toml
```

Deviations from the spec, to state in the PR: `tests/fixtures/` becomes the dev-only crate `review-testkit` so core and CLI tests share it. There is no fixture cache (builds take milliseconds). Line units are implicit (hunk ranges plus blobs), because reconstruction proves completeness. Config is recorded by oid and not parsed until M1. Cohorts arrive in M1. The `cargo tree` assertion becomes `cargo-deny` bans.

## Interfaces (the names every task shares)

```rust
// review-core
pub struct Options { pub max_blob_bytes: u64, pub max_hunks: usize, pub rename_percentage: f32, pub rename_limit: usize } // Default + Serialize
pub enum Error { Usage(String), Git(String), Conservation(String) }   // thiserror; Usage and Git => exit 2, Conservation => 1
pub fn escape_text(bytes: &[u8]) -> String;
pub struct Repo;   // opens hardened
impl Repo { pub fn open(path: &Path) -> Result<Repo, Error>;
            pub fn resolve_commit(&self, spec: &str) -> Result<gix::ObjectId, Error>;
            pub fn merge_base(&self, a: gix::ObjectId, b: gix::ObjectId) -> Result<gix::ObjectId, Error>;
            pub fn read_at(&self, commit: gix::ObjectId, path: &str) -> Result<Option<(gix::ObjectId, Vec<u8>)>, Error>; }
pub enum Status { Added, Deleted, Modified, Renamed, Copied, TypeChange }
pub struct FileChange { pub status: Status, pub old_path: Option<Vec<u8>>, pub new_path: Option<Vec<u8>>,
    pub old_mode: Option<u16>, pub new_mode: Option<u16>, pub old_oid: Option<gix::ObjectId>, pub new_oid: Option<gix::ObjectId>, pub similarity: Option<u16> }
pub struct DiffStats { pub rename_limit_exceeded: bool }
pub fn file_changes(repo: &Repo, base: gix::ObjectId, head: gix::ObjectId, opts: &Options) -> Result<(Vec<FileChange>, DiffStats), Error>; // sorted by (new_path or old_path)
pub struct LineHunk { pub old_start: usize, pub old_len: usize, pub new_start: usize, pub new_len: usize }
pub fn diff_lines(old: &[u8], new: &[u8]) -> Vec<LineHunk>;
pub fn apply_hunks(old: &[u8], new: &[u8], hunks: &[LineHunk]) -> Vec<u8>;
pub fn hunk_fingerprint(old: &[u8], new: &[u8], h: &LineHunk, old_path: Option<&[u8]>, new_path: Option<&[u8]>) -> String; // sha256 hex; reads up to 3 unchanged lines each side from `old`
pub fn build_model(repo_path: &Path, base: &str, head: &str, rules: Option<&str>, opts: &Options) -> Result<Model, Error>; // rules None = read rules from `base`, recorded as not explicit
pub fn check_conservation(repo_path: &Path, model: &Model, opts: &Options) -> Result<(), Error>;
impl Model { pub fn to_json(&self) -> String; }   // serde_json::to_string_pretty + trailing newline
// review-testkit
pub struct RepoBuilder;  // new(), path(), write(rel, bytes), symlink(rel, target), remove(rel), chmod_x(rel), git(args)->String, commit(msg)->String (oid hex), branch(name), checkout(name)
pub struct Scenario { pub repo: RepoBuilder, pub base: String, pub head: String }
pub fn git_name_status(repo: &Path, base: &str, head: &str) -> Vec<String>;   // oracle: `git diff --name-status --no-renames`, scrubbed env, sorted
```

Model JSON shape: `{schema_version, analyzer_version, revisions{base,head,merge_base}, rules{explicit, oids[]}, config{source:"base"|"builtin", path, oid}, files[{status, old_path, new_path, old_mode, new_mode, old_oid, new_oid, similarity_percent}], hunks[{id, fingerprint, file, old_start, old_len, new_start, new_len, change_kind:"edit", content_kind:"code"}], not_analyzed[{path, reason}]}`. `files` are sorted by path bytes, `hunks` by (file, old_start), `file` is an index into `files`. Reasons: binary, submodule, symlink, too_large, lfs_pointer, non_utf8, rename_limit_exceeded, hunk_cap_exceeded. Hunk fingerprint = sha256 over `old_path NUL new_path NUL removed bytes NUL added bytes NUL up to 3 unchanged lines before NUL up to 3 unchanged lines after` (raw bytes with line terminators, no normalization, from the old blob). Hunk id = sha256(fingerprint ‖ ordinal), where ordinal counts earlier hunks in the same file with the same fingerprint. Neither contains a line number (ADR 0013). A file-level unit with no line changes becomes one hunk with no lines (ADR 0009).

---

### Task 1: Workspace, gate config and `escape_text`

**Files:** Create the root config files, `crates/review-core/{Cargo.toml,src/lib.rs,src/text.rs}`; modify `Taskfile.yml`.

- [ ] **Step 1: Write failing tests in `text.rs`** (`#[cfg(test)]`): `plain_ascii_unchanged` ("abc-1" stays), `escapes_c0_and_del` (the byte 0x1b followed by `[31m` becomes the text `\x1b[31m`, so the output has no ESC byte; newline becomes `\x0a`; 0x7f becomes `\x7f`), `escapes_c1` (U+0085 becomes `\u{85}`), `invalid_utf8_bytes` (`[0xff]` becomes `\xff`), `backslash_is_escaped` (`a\b` becomes `a\\b`), `keeps_non_ascii_letters` ("é" stays), `escaping_is_injective` (proptest: distinct byte strings never give equal output).
- [ ] **Step 2:** Create the workspace and run `cargo test -p review-core`. Expected: FAIL (function missing).
- [ ] **Step 3:** Implement `pub fn escape_text(bytes: &[u8]) -> String`. Walk with `std::str::from_utf8` chunks. Bijective rules from the tests. Lowercase hex.
- [ ] **Step 4:** Add the gate. `Cargo.toml` workspace (members `crates/*`, `resolver = "3"`, edition 2024, `rust-version = "1.95"`, `[workspace.lints.rust] unsafe_code = "forbid"`), `rust-toolchain.toml` (channel `1.100`, components rustfmt and clippy), `rustfmt.toml`, `clippy.toml` (`disallowed-methods` for `std::process::Command::new`, reason "never execute reviewed code (I2)"), `deny.toml` (licenses: allow only licenses you verified are AGPL-3.0-compatible and that the tree needs; `[bans]` deny reqwest, curl, hyper, openssl, rustls, native-tls, tokio, ssh2, gix-credentials, gix-prompt, gix-merge, plus `[[bans.features]] crate = "gix-transport" deny = ["blocking-client"]`). Taskfile: add `fmt` (`cargo fmt --all --check`), `clippy` (`cargo clippy --workspace --all-targets -- -D warnings`), `test` (`cargo test --workspace`), `deny` (`cargo deny check`), and put them before `compliance` in `ci`.
- [ ] **Step 5: Prove the Command ban.** Temporarily add `std::process::Command::new("true");` to `lib.rs`. Run `task clippy`. Expected: FAIL naming `disallowed_methods`. Remove it.
- [ ] **Step 6:** Run `task ci`. Expected: PASS, with `escaping_is_injective` showing its case count.
- [ ] **Step 7: Commit** the tests, then the code and gate files, in two commits.

### Task 2: `review-testkit`

**Files:** Create `crates/review-testkit/{Cargo.toml,src/lib.rs}`, `crates/review-testkit/tests/builder.rs`.

**Interfaces:** Produces `RepoBuilder`, `Scenario`, `git_name_status` as listed above.

- [ ] **Step 1: Failing tests** in `builder.rs`: `commits_are_deterministic` (build the same two-commit repo in two temp dirs: equal oids), `global_config_does_not_leak` (set `GIT_CONFIG_GLOBAL` of the test process to a file with `user.name = Leak`, then commit: author is `Fixture Author`), `name_status_oracle_has_no_renames` (a pure rename gives `["A\tnew", "D\told"]`).
- [ ] **Step 2:** Run `cargo test -p review-testkit`. Expected: FAIL.
- [ ] **Step 3:** Implement `RepoBuilder`. Every git call uses `Command::env_clear()`, `PATH` kept, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, fixed `GIT_AUTHOR_*`/`GIT_COMMITTER_*` (`Fixture Author <fixture@example.invalid>`), a date that advances 60 s per commit from `2026-01-01T00:00:00+0000`, and `-c core.hooksPath=/dev/null -c commit.gpgsign=false -c core.autocrlf=false -c init.defaultBranch=main`. Temp dirs come from `tempfile`. The crate has `#![allow(clippy::disallowed_methods)]` and `publish = false`.
- [ ] **Step 4:** Run the tests. Expected: PASS. **Step 5: Commit** in two commits.

### Task 3: Hardened open, revisions and merge-base

**Files:** Create `crates/review-core/src/{error,repo}.rs`, `tests/open.rs`; add scenarios `config_trap`, `replace_ref`, `with_alternates`, `shallow`, `sha256`, `reftable`, `annotated_tag`, `diverged`, `unrelated` to `scenarios.rs`. `shallow` is built with `git clone --depth 1 file://...` from a local fixture (fixture tooling only). `reftable` needs `git init --ref-format=reftable` (installed git is 2.56).

**Interfaces:** Produces `Error`, `Repo` (see above). Consumes `RepoBuilder`.

- [ ] **Step 1: Failing tests** in `open.rs`:
  - `repo_local_config_is_filtered`: in `config_trap` (the repo config, written by plain file write after the last commit, sets `core.fsmonitor`, `core.hooksPath`, `core.editor`, `diff.x.textconv`, `filter.y.smudge`, `user.name`, and an `[include] path`), each key gives `None` through `string_filter` with the reject function, and `Some` when the same repo is opened with `Options::isolated()` alone. This proves the filter is load-bearing.
  - `replace_refs_are_off`: after `git replace`, `read_at` returns the original bytes.
  - `alternates_refused`: `Repo::open` on `with_alternates` returns `Error::Usage` that names `alternates`. `shallow_refused`: the same for `shallow`, naming `shallow`.
  - `sha256_and_reftable_never_misread`: on each, `Repo::open` followed by `resolve_commit("HEAD")` and `read_at` either returns the correct bytes or an `Error`. It never returns wrong content or a missing file. State which outcome you observed in the commit message.
  - `option_like_revisions_rejected`: `resolve_commit("-h")` and `("--upload-pack=x")` return `Err(Error::Usage(_))`.
  - `annotated_tag_peels_to_commit`; `merge_base_uses_fork_point` (on `diverged`, `merge_base(main_tip, feature_tip)` is the fork commit); `unrelated_histories_error` (`Error::Usage` containing `merge base`); `read_at_missing_is_none`.
- [ ] **Step 2:** Run `cargo test -p review-core --test open`. Expected: FAIL.
- [ ] **Step 3:** Implement `Repo::open` (check the alternates file and the common dir's `shallow` file first (plain file-existence checks); open with the verified options, exposing `pub(crate) fn reject_repo_local`), `resolve_commit` (reject specs starting with `-` before calling `rev_parse_single`, then peel), `merge_base` (`None` becomes `Usage`), `read_at` (`lookup_entry_by_path`, check mode, return oid and bytes). Add `gix` with the pinned features and `thiserror`.
- [ ] **Step 4:** Run the tests. Expected: PASS. **Step 5: Commit** (tests, then code).

### Task 4: File-level changes

**Files:** Create `crates/review-core/src/changes.rs`, `tests/changes.rs`; add scenarios `rename_pure`, `rename_edit`, `mode_only`, `mode_and_edit`, `empty_file_added`, `symlink_added`, `file_to_symlink`, `submodule_added`, `deleted`, `binary_modified`, `many_renames` to `scenarios.rs`.

- [ ] **Step 1: Failing tests:** one test per scenario asserting the status, modes, `similarity` (`None` for the pure rename, `Some(_)` for rename plus edit) and oids from the spike's matrix. Also `agrees_with_git_name_status` (loop over every non-poisoned scenario: the set of paths our changes touch, old and new, equals the path set of `git_name_status`, which runs with `--no-renames`. Renames are asserted by the per-scenario tests above, not by git), `directory_rename_entries_are_dropped` (only per-file renames come back), and `rename_limit_flag` (`many_renames` with `rename_limit = 2` sets `rename_limit_exceeded`).
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement `file_changes` with the verified platform snippet and `tree_with_rewrites`. Peel commit ids to trees. Sort by path bytes.
- [ ] **Step 4:** Run. Expected: PASS. **Step 5: Commit** (tests, then code). Add `gix-diff`, `gix-filter` and `gix-worktree` with the spike's feature flags and justify them in the commit.

### Task 5: Line diff, hunk identity

**Files:** Create `crates/review-core/src/{linediff,id}.rs`, `tests/linediff.rs`.

- [ ] **Step 1: Failing tests:** the spike's ten cases by name (`simple_edit`, `crlf_to_lf`, `final_newline_added`, `final_newline_removed`, `empty_to_content`, `content_to_empty`, `identical_has_no_hunks`, `non_utf8_bytes`, `ten_thousand_lines`) each asserting that `apply_hunks(old, new, &diff_lines(old, new)) == new`. Add a proptest `reconstruction` (512 cases, alphabet `a b x 0xff \r \0 \n`) that also asserts hunks are sorted, non-overlapping and in range. Add fingerprint tests: `fingerprint_has_no_line_numbers` (the same edit with identical neighbors at line 3 and line 90 gives equal fingerprints), `moved_hunk_changes_fingerprint` (the same added line placed between different neighbors gives different fingerprints), `context_is_three_lines` (changing the 4th unchanged line away leaves the fingerprint equal, changing the 3rd changes it), `no_normalization` (a trailing space, a CR, or U+200B in the added line each change the fingerprint), `fingerprint_depends_on_path`, and `ordinal_separates_equal_hunks` (two identical hunks with identical neighbors in one file get different ids and equal fingerprints).
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement `diff_lines` (Histogram plus `postprocess_lines`; guard `len >= i32::MAX` by returning one whole-file hunk), `apply_hunks`, and `hunk_fingerprint` with `sha2` (split lines keeping terminators). Explain `sha2` (RustCrypto, MIT/Apache-2.0, pure Rust) in the commit.
- [ ] **Step 4:** Run. Expected: PASS. **Step 5: Commit.**

### Task 6: `build_model`, degradation, config from base

**Files:** Create `crates/review-core/src/model.rs`, `tests/model.rs`; add scenarios `non_utf8`, `lfs_pointer`, `large_blob`, `config_in_base`, `config_only_in_head`, `stack` (trunk with config A, a parent branch whose config is weakened, a head on the parent), `bidi`, `odd_paths`, `identical` to `scenarios.rs`.

- [ ] **Step 1: Failing tests:**
  - `binary_is_file_level_only`, `submodule_symlink_lfs_are_not_analyzed` (reason strings as in the model shape), `non_utf8_still_has_hunks_and_is_listed`, and `too_large_with_small_cap` (`max_blob_bytes = 10`).
  - `hunk_cap_degrades_later_files` (`max_hunks = 1`: files after the cap become file-level with reason `hunk_cap_exceeded`, in path order, and nothing is dropped).
  - `config_read_from_base`, `config_only_in_head_is_ignored` (`config.source == "builtin"`), and `config_oid_is_recorded`.
  - `rules_default_to_base_and_say_so` (`rules: None` gives `rules.explicit == false` and the base commit in `rules.oids`). `explicit_rules_win_over_stack_parent` (on `stack`, `base` = parent and `rules` = trunk: `config.oid` is trunk's config, not the parent's, and `rules.explicit == true`).
  - `diff_range_starts_at_merge_base` (on `diverged`, `revisions.merge_base` is the fork commit and files from the base-only branch do not appear).
  - `every_hunk_is_edit_code`, `base_equals_head_is_empty` (no files, no hunks).
  - `two_builds_are_equal` and `json_is_valid_for_odd_paths` (newline, ESC and `0xff` in names parse with `serde_json` and round-trip through `escape_text`).
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement `Options` (Default), `Model` with `Serialize`, `build_model`, `analyzer_version` (hex sha256 of `include_bytes!("../../../Cargo.lock")`, `include_bytes!("../../../rust-toolchain.toml")`, the serialized options, the constant `"builtin-0"`, and `env!("REVIEW_CORE_SRC_HASH")`). Add `crates/review-core/build.rs`, which hashes every file under `src/` in path order with `sha2` (a build-dependency) and prints `cargo:rustc-env=REVIEW_CORE_SRC_HASH=<hex>` plus `cargo:rerun-if-changed=src`. Explain the build script in the commit. Tests: `analyzer_version_changes_with_options` and `analyzer_version_has_source_hash` (the env value is 64 hex characters), and `Model::to_json`. Binary rule: NUL within the first 8,192 bytes. LFS rule: starts with `version https://git-lfs.github.com/spec/v1\n` and is under 1 KiB. Read sizes with `find_header` first.
- [ ] **Step 4:** Run. Expected: PASS. **Step 5: Commit.**

### Task 7: `check_conservation`

**Files:** Create `crates/review-core/src/verify.rs`, `tests/conservation.rs`.

- [ ] **Step 1: Failing tests:**
  - `every_scenario_conserves` (build and check every non-poisoned scenario).
  - Tamper tests, each expecting `Error::Conservation`: `dropped_hunk_is_caught`, `shifted_range_is_caught`, `overlapping_hunks_are_caught`, `dropped_file_unit_is_caught`, `edited_oid_is_caught`, `duplicate_hunk_id_is_caught` (one hunk duplicated and another dropped keeps the count but fails), `missing_path_is_caught` (a model that omits a changed path fails tree completeness even if each listed file reconstructs).
  - `path_set_matches_git` (model paths, old and new, against `git_name_status`, which runs with `--no-renames`).
  - A proptest `random_blob_pairs_conserve` (512 cases): write random byte vectors as two commits of one file, then `build_model` and `check_conservation` pass. Print the case count in the test output.
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement `check_conservation`: recompute the model with `build_model` and require equality with the given one, so any tampering is caught. Independently, for each text file unit read both blobs, check hunks are sorted, non-overlapping and in range, and `apply_hunks(old, new, hunks) == new` byte for byte. Tree completeness: run a second tree diff with rename tracking off (still our own platform) and require that the old and new paths named by the model's file units equal its changed-path set. The hunk IDs must be unique and equal the set recomputed from the blobs.
- [ ] **Step 4:** Run. Expected: PASS. **Step 5: Commit.**

### Task 8: CLI

**Files:** Create `crates/review-cli/{Cargo.toml,src/lib.rs,src/main.rs,src/bin/rvt.rs,tests/cli.rs}`, `crates/review-cli/tests/snapshots/`.

- [ ] **Step 1: Failing tests** (run the built binary via `env!("CARGO_BIN_EXE_review-tool")`):
  - `model_is_byte_identical_across_processes` (two runs, equal stdout).
  - `model_snapshots` (insta, JSON of three scenarios, with `analyzer_version` redacted).
  - `check_passes_with_exit_0`, `usage_errors_exit_2` (missing `--base`, bad rev, alternates repo, shallow repo).
  - `rules_line_on_stderr` (the `stack` scenario with and without `--rules`: stderr says `explicit` or `from --base`, and the oids match the model).
  - `raw_escapes_control_bytes` (`odd_paths` and `bidi`: stdout has no byte below 0x20 other than `\n` and no ESC).
  - `rvt_alias_matches` (`rvt model` equals `review-tool model`).
  - I7 has no test of its own: the `cargo-deny` bans in `task deny` guard it.
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement `pub fn run() -> std::process::ExitCode` with `clap` derive (subcommands `model`, `raw`, `check`; flags `--repo`, `--base`, `--head`, and `--rules` on `model` and `check`). Every run prints `base=<oid> head=<oid> merge_base=<oid> rules=<oids> (explicit|from --base)` to stderr (ADR 0010). `raw` prints per file `--- old` / `+++ new` headers with escaped paths, then `@@ -a,b +c,d @@` and each removed or added line escaped and prefixed. Binary and non-text files print `Binary files differ`. `check` prints `conservation: ok (N files, M hunks)`. Map errors to exit codes. Both `main.rs` and `rvt.rs` call `run()`. Explain `clap` (MIT/Apache-2.0, build-time proc macros) in the commit.
- [ ] **Step 4:** Run `cargo insta test --check` or `cargo test`. Review snapshots by eye before accepting. Expected: PASS. **Step 5: Commit.**

### Task 9: Never-execute

**Files:** Create `crates/review-testkit/src/bin/fixture.rs`, `crates/review-core/tests/never_execute.rs`; add scenario `poisoned`; modify `Taskfile.yml`.

- [ ] **Step 1: Failing tests:**
  - `poisoned_config_has_every_listed_key`: the fixture's config text contains each key named in the spec's poisoned-fixture paragraph (including `core.askPass`, `diff.external`, `gpg.program`, `uploadpack.packObjectsHook`, `url.*.insteadOf`), so the list cannot silently shrink.
  - `trap_is_armed`: run real `git diff --textconv -M` against `poisoned` (our own synthetic repo, scrubbed env). The sentinel appears. Delete it. A trap that cannot fire proves nothing.
  - `engine_never_executes_payloads`: `build_model` and `check_conservation` on `poisoned`, then assert the sentinel does not exist.
  - `poisoned_repo_still_models_correctly`: the model has the expected files and hunks, so a poisoned `.gitattributes` (`* diff=evil filter=evil -diff`) does not hide logic as binary.
  - `head_attributes_cannot_hide_a_file`: a head `.gitattributes` with `*.py -diff` leaves the Python hunks in the model.
- [ ] **Step 2:** Run. Expected: FAIL (scenario missing).
- [ ] **Step 3:** Build `poisoned` in a temp root with `repo/` and an executable `payload.sh` that does `touch <root>/SENTINEL`. The scenario commits `.gitattributes`, sets the config keys listed in the spec's poisoned-fixture paragraph by plain file write as the very last step, adds `info/attributes`, a replace ref, a `.gitmodules` with an `ext::` URL, and the include file. Add the `fixture` bin: `fixture poisoned DIR` prints `base head`. Add Taskfile `exec-check` (Linux only: build, create the fixture, run `strace -f -e trace=execve,execveat -o LOG target/debug/review-tool model ...`, require `grep -cE '^[0-9]* *execve(at)?\(' LOG` equals 1). The hosted workflow gains `strace` in the follow-up CI PR.
- [ ] **Step 4:** Run the tests. Expected: PASS. On macOS, `exec-check` is skipped with a message. **Step 5: Commit.**

### Task 10: Docs, review and PR

**Files:** Create `crates/review-core/AGENTS.md`, `corpus/manifest.example.toml`; modify `README.md`, the spec's layout section.

- [ ] **Step 1:** `crates/review-core/AGENTS.md`: the invariant-sensitive rules (hardened open only through `Repo`, no repo-local config values, no gix resource caches, escape all output, ordered JSON, no network).
- [ ] **Step 2:** `corpus/manifest.example.toml` with invented names and the real keys (`label`, `repo`, `base`, `head`, `shape`, `late_find`). Update the README status and the spec's layout and deviations.
- [ ] **Step 3:** Run `task ci`, `task privacy`. Expected: both pass. Paste the summary lines, including the proptest case counts and the number of tests.
- [ ] **Step 4:** Ask an Opus reviewer (a different model from the author) to review the branch against the spec, ADRs 0008 to 0013 and this plan's Review Focus. Triage its findings in the PR.
- [ ] **Step 5:** Push the branch and open the PR against `m0a-governance` (or `main` once M0a merges). Body: tested, not tested, known gaps, deviations (list above), and the reviewer's findings. Stop and wait for the owner.

---

## Self-review

- **Coverage:** every spec section for M0b has a task: invariants I1 (Tasks 5, 7), I2 (3, 4, 9), I3 (1, 8), I4 (6), I5 (6, 8), I6 (6), I7 (1 gate, 8). Fixtures are listed per task. Governance docs, CI and ADRs came with M0a.
- **Types:** `Repo`, `Options`, `Error`, `FileChange`, `LineHunk`, `Model` and the testkit API are defined once above. Tasks call them by those names.
- **Gaps stated:** hosted CI cannot run yet (token scope). `exec-check` runs only on Linux. Cross-platform snapshot equality is checked by hosted CI after the workflow lands. The merge-base config union (ADR 0010) and config parsing are M1. The view-level hunk-ID check (ADR 0009 c) has no view until M2: M0b tests its model-side twin (unique IDs). sha256 and reftable repos are untested by the spike, so Task 3 decides by observation.
- **Proportion:** the plan is longer than the spec's M0 section, because it fixes names and test lists that the spec leaves open. Bodies are not written out.
